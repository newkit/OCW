//! Free-ride path (spec §5.2): the rider's path is a list of edges (with
//! their riding direction) that is extended on the fly – automatically
//! where the road just continues, at the lock point before a junction with
//! the chosen exit (§2.2.1), and with a U-turn loop at dead ends, at the
//! region border and on request (§2.2.2).
//!
//! The rider still moves in 1D: the distance along the path. Corners at
//! junctions are rounded (a fillet of up to [`MAX_FILLET_TRIM_M`] each
//! side), so the lateral offset carries over smoothly instead of following
//! the raw graph corner. Old steps far behind the rider are dropped, so
//! memory stays bounded on long rides; step indices keep counting.
//!
//! The geometry is a pure function of the step list, so the server, the
//! client's prediction and the client's copy of other riders' paths agree.
//!
//! **Routes** (spec §2.7, §2.2.1 route mode): a path may follow a
//! [`RoutePlan`]. It is then extended with the route's next step instead of
//! the default exit (at a junction the route's exit becomes the default, so
//! the overlay shows the route's direction); choosing another exit leaves
//! the route, and [`RidePath::rejoin_route`] finds the way back. Whether a
//! step is on the route is again a pure function of the step list (a step
//! is on the route when it is the route's next step, or – off the route –
//! when it rides a later route edge in the route's direction), so the
//! server and the clients agree on it without sending it.
//!
//! **Off-road parts of a route** (spec 2.2.1, M7): a route's track step
//! ([`Segment::Track`], the [`TrackPart`] polyline of its plan) is pushed
//! like the road just continuing – where the edge step before it ends,
//! and the next edge step where it ends. No junction, no traffic, no
//! U-turn on it: the rider rides the line through the terrain (its
//! heights and surfaces from the plan).

use std::sync::Arc;

use crate::graph::VertexId;
use crate::graph_route::{RoutePlan, TRACK_WIDTH_M, TrackPart};
use crate::network::ring::{RING_MAX_M, RingRide, RingRule, RingRules};
use crate::network::{ARRIVAL_HEADING_M, Junction, RoadNetwork, SHARP_DEG, signed_angle, unit};
use crate::route::{Route, RoutePoint};
use crate::surface::Surface;
use crate::track::Track;

/// The exit choice locks at the latest this far before a junction (spec
/// 2.2.1, *Changeable until the last moment*, v-next: was 20 m for every
/// exit): just before the rounded corner, which starts at most
/// [`MAX_FILLET_TRIM_M`] before the junction, so the corner is never under
/// the rider when the exit locks. Exits that need a slow-down lock
/// earlier ([`exit_lock_distance`]).
pub const LOCK_M: f64 = 12.0;
/// The path is extended through plain road continuations this far ahead.
pub const HORIZON_M: f64 = 2000.0;
/// Most junctions [`RidePath::preview`] decides ahead of the rider.
pub const PREVIEW_MAX_STEPS: usize = 64;
/// Steps that ended more than this far behind the rider are dropped.
pub const KEEP_BEHIND_M: f64 = 600.0;
/// Path points lie at most this far apart on junction surfaces (m).
const JUNCTION_STEP_M: f64 = 0.5;
/// Radius of the rounded corner at junctions (m).
pub const FILLET_RADIUS_M: f64 = 8.0;
/// The climb of a rounded corner is spread over up to this much road
/// before and after it (m, see `RidePath::blend_corner_heights`).
pub const CORNER_BLEND_M: f64 = 20.0;
/// A rounded corner starts at most this far before the junction (m); less
/// than [`LOCK_M`], so it is never under the rider when the exit locks.
pub const MAX_FILLET_TRIM_M: f64 = 10.0;
/// Largest radius of the U-turn loop (m); on narrower roads it is smaller
/// ([`uturn_radius`]).
pub const UTURN_RADIUS_M: f64 = 4.0;
/// Smallest radius of the U-turn loop (m): on paths narrower than ~3.8 m
/// the loop still overhangs a little, ridden at walking pace.
pub const UTURN_MIN_RADIUS_M: f64 = 1.5;
/// The loop stays this far inside the road edge (m).
pub const UTURN_EDGE_MARGIN_M: f64 = 0.4;
/// Before the loop the rider is steered to the centreline over this
/// distance (m), so the loop – centred on it – stays on the road.
pub const UTURN_RUNUP_M: f64 = 20.0;
/// How far beyond the slow-down a manual U-turn on a one-way road may move
/// ahead to the first stretch that may be ridden back (m).
pub const UTURN_ONEWAY_AHEAD_M: f64 = 300.0;
/// Highest speed through the U-turn loop (m/s, ~10 km/h, spec §2.2.2).
pub const UTURN_SPEED_MPS: f64 = 2.8;
/// Sideways acceleration through tight U-turn loops (m/s²).
pub const UTURN_LATERAL_MPS2: f64 = 2.5;

/// Radius of the U-turn loop on a road `width_m` wide: the loop is `2 r`
/// wide, centred on the centreline, and stays [`UTURN_EDGE_MARGIN_M`]
/// inside the edges (spec §2.2.2).
pub fn uturn_radius(width_m: f64) -> f64 {
    (width_m / 2.0 - UTURN_EDGE_MARGIN_M).clamp(UTURN_MIN_RADIUS_M, UTURN_RADIUS_M)
}

/// Speed through a U-turn loop of radius `r`.
pub fn uturn_speed(r: f64) -> f64 {
    (UTURN_LATERAL_MPS2 * r).sqrt().min(UTURN_SPEED_MPS)
}

/// How far a loop of radius `r` reaches ahead of where it starts (m).
fn uturn_reach(r: f64) -> f64 {
    (1.0 + 3f64.sqrt()) * r
}
/// Speed through a turn sharper than 120° (m/s, ~15 km/h, spec §5.2).
pub const SHARP_TURN_SPEED_MPS: f64 = 4.2;
/// Deceleration of the automatic slow-down (m/s²).
pub const SLOW_DOWN_MPS2: f64 = 2.0;
/// Junction turns sharper than this (degrees) are taken at a speed with at
/// most [`CORNER_LATERAL_MPS2`] sideways acceleration in the rounded corner.
pub const CORNER_DEG: f64 = 60.0;
/// Sideways acceleration through junction corners (m/s², ~22 km/h at 8 m).
pub const CORNER_LATERAL_MPS2: f64 = 4.5;

/// How far before a junction its exit locks at the earliest for a rider
/// at `speed`: [`LOCK_M`], plus the room to slow down for the sharpest
/// turn (the turn must be known before the rider brakes for it) – the
/// lock of an exit that needs a slow-down ([`exit_lock_distance`]).
pub fn lock_distance(speed: f64) -> f64 {
    let v0 = SHARP_TURN_SPEED_MPS;
    LOCK_M + ((speed * speed - v0 * v0) / (2.0 * SLOW_DOWN_MPS2)).max(0.0)
}

/// How far before a junction the exit with turn angle `angle_deg` locks
/// for a rider at `speed` (spec 2.2.1, *Changeable until the last moment*,
/// v-next): an exit that needs no slow-down (at most [`CORNER_DEG`] off
/// straight: no corner speed limit) at [`LOCK_M`]; a turn that slows the
/// rider down at [`lock_distance`] (its braking room, counted to the
/// sharp-turn speed, the lowest a junction corner asks for). The junction
/// locks when the rider reaches the lock point of the exit chosen then;
/// until that point any exit whose own lock point is still ahead may be
/// chosen.
pub fn exit_lock_distance(speed: f64, angle_deg: f64) -> f64 {
    if angle_deg.abs() > CORNER_DEG {
        lock_distance(speed)
    } else {
        LOCK_M
    }
}

/// Why a U-turn loop is in the path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TurnReason {
    /// The road ends (spec §2.2.2).
    DeadEnd,
    /// The region ends and no neighbouring package is installed.
    Boundary,
    /// The rider asked for it.
    Manual,
    /// The world is offline and the road leaves the tiles on the device
    /// (spec 4.7.4, [`crate::cached_area`]).
    Uncached,
    /// The road leaves what is built of the world (spec 4.7.5 W3 (a),
    /// E5): "End of the built world – not built yet"
    /// ([`crate::RoadNetwork::at_built_edge`]).
    BuiltEdge,
}

/// One piece of a path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Segment {
    /// Along graph edge `edge` from `from_m` to `to_m`, metres from its
    /// `from` vertex (`from_m > to_m`: against the edge's direction).
    Edge { edge: usize, from_m: f64, to_m: f64 },
    /// A U-turn loop where the previous segment ends.
    Turnaround(TurnReason),
    /// Off-road part `i` of the route the path follows
    /// ([`RoutePlan::track`]): from where the previous edge step ends to
    /// where the next one starts.
    Track(u32),
}

impl Segment {
    /// The full edge in a direction.
    pub fn whole(net: &RoadNetwork, edge: usize, forward: bool) -> Self {
        let len = net.geometry(edge).length();
        let (from_m, to_m) = if forward { (0.0, len) } else { (len, 0.0) };
        Self::Edge { edge, from_m, to_m }
    }
}

#[derive(Debug, Clone)]
struct Step {
    seg: Segment,
    /// The edge whose width, surface and name apply (the turnaround's:
    /// the edge it turns on).
    edge: usize,
    /// Path distance where the step starts.
    start_m: f64,
    /// Rounded corner from the previous step (starts at the previous
    /// step's trimmed end, ends on this step's raw line at `trim_start`).
    fillet: Vec<[f64; 3]>,
    fillet_len: f64,
    /// Raw centreline of the segment and its cumulative distances.
    raw: Vec<[f64; 3]>,
    raw_cum: Vec<f64>,
    trim_start: f64,
    /// Ridden centreline: fillet + raw from `trim_start` to its end minus
    /// the next step's `trim_start`.
    points: Vec<[f64; 3]>,
    len_m: f64,
    /// Turn angle into this step (degrees, positive = right).
    entry_angle_deg: f64,
    /// Route progress after this step, and which route step this step
    /// rides (`None`: off the route, or no route).
    route: RouteState,
    plan_index: Option<usize>,
    /// What the step slows riders down to where it starts, and how long
    /// that holds from there ([`RidePath::step_slow`]); worked out with the
    /// path's index ([`RidePath::index_steps`]).
    slow: Option<(f64, f64)>,
    /// The riding line of the step's road
    /// ([`crate::riding_line::RoadLayout::line`]), and eased over a window
    /// that lies on roads with this line; from the index too.
    line_m: f64,
    eased_m: f64,
}

/// Where a path is on its route (spec §2.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteState {
    /// On the route: step `next` of lap `lap` comes next.
    On { next: usize, lap: u32 },
    /// Off the route since route step `left_at`; a later step of the path
    /// that rides a route edge (from `left_at` on) in the route's direction
    /// rejoins it.
    Off { left_at: usize, lap: u32 },
    /// The route was ridden to its end (not a loop); free ride from here.
    Finished,
}

/// Progress on the route at a point of the path (HUD, spec §2.7).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RouteProgress {
    pub on_route: bool,
    pub finished: bool,
    /// Lap (0 = the first).
    pub lap: u32,
    /// Route distance ridden in this lap and the lap's length (m).
    pub done_m: f64,
    pub length_m: f64,
}

impl Step {
    fn raw_len(&self) -> f64 {
        *self.raw_cum.last().unwrap_or(&0.0)
    }

    fn end_m(&self) -> f64 {
        self.start_m + self.len_m
    }

    fn forward(&self) -> bool {
        match self.seg {
            Segment::Edge { from_m, to_m, .. } => to_m >= from_m,
            Segment::Turnaround(_) | Segment::Track(_) => true,
        }
    }

    /// The path distance of the point `offset` metres along the step's
    /// edge (from its `from` vertex); `None` where the step does not pass
    /// there, and for a loop or an off-road part.
    fn distance_at(&self, offset: f64) -> Option<f64> {
        let Segment::Edge { from_m, to_m, .. } = self.seg else {
            return None;
        };
        let along = (offset - from_m).abs();
        let within = (offset - from_m) * (to_m - from_m) >= 0.0 && along <= (to_m - from_m).abs();
        within.then_some(self.start_m + self.fillet_len + (along - self.trim_start))
    }

    /// Whether the step starts or ends within [`NEAR_M`] of `near_m`.
    fn is_near(&self, near_m: f64) -> bool {
        (self.start_m - near_m).abs() < NEAR_M || (self.end_m() - near_m).abs() < NEAR_M
    }

    /// Recomputes the ridden points for the next step's trim.
    fn rebuild(&mut self, next_trim: f64) {
        let mut pts = self.fillet.clone();
        let end = (self.raw_len() - next_trim).max(self.trim_start);
        let body = slice(&self.raw, &self.raw_cum, self.trim_start, end);
        let skip = usize::from(!pts.is_empty());
        pts.extend(body.into_iter().skip(skip));
        self.len_m = polyline_len(&pts);
        self.points = pts;
    }

    /// Direction of the raw line at its end (over the last metres).
    fn raw_end_dir(&self) -> [f64; 2] {
        let len = self.raw_len();
        let a = point_at(&self.raw, &self.raw_cum, (len - 5.0).max(0.0));
        let b = point_at(&self.raw, &self.raw_cum, len);
        unit([b[0] - a[0], b[2] - a[2]])
    }

    fn raw_start_dir(&self) -> [f64; 2] {
        let len = self.raw_len();
        let a = point_at(&self.raw, &self.raw_cum, 0.0);
        let b = point_at(&self.raw, &self.raw_cum, len.min(5.0));
        unit([b[0] - a[0], b[2] - a[2]])
    }
}

/// How near a step must start or end for [`RidePath::distance_of`] (m).
const NEAR_M: f64 = 500.0;

/// An edge step near a rider ([`RidePath::edge_steps_near`]).
#[derive(Debug, Clone, Copy)]
pub struct EdgeStep<'a> {
    pub edge: usize,
    pub forward: bool,
    step: &'a Step,
}

impl EdgeStep<'_> {
    /// The path distance of the point `offset` metres along the edge (from
    /// its `from` vertex); `None` where the step does not pass there.
    pub fn distance_at(&self, offset: f64) -> Option<f64> {
        self.step.distance_at(offset)
    }
}

/// A rider's free-ride path through the road graph.
#[derive(Debug, Clone)]
pub struct RidePath {
    net: Arc<RoadNetwork>,
    /// The route this path follows, if any.
    plan: Option<Arc<RoutePlan>>,
    /// The off-road parts its [`Segment::Track`] steps ride (the route's;
    /// also on the clients' copies of other riders' paths).
    tracks: Option<Arc<Vec<TrackPart>>>,
    /// Index of `steps[0]` among all steps of this path.
    first_index: u64,
    steps: Vec<Step>,
    /// The rider's setting for roundabouts ([`RingRule`]).
    ring_rules: RingRules,
    /// Geometry of the steps kept (distance 0 = `steps[0].start_m`).
    route: Route,
    /// The edge steps as (edge, index in `steps`), sorted: where the path
    /// rides an edge ([`Self::distance_of`]). Rebuilt with the geometry.
    by_edge: Vec<(usize, usize)>,
    /// Where each step starts, side by side ([`Self::step_index_at`] is
    /// asked many times a tick).
    starts: Vec<f64>,
    /// The junction the path ends at, extended as far as it goes without a
    /// decision ([`Self::known_junction`]).
    junction: Option<Arc<Junction>>,
}

/// How far a rounded corner's line may cut across the inside of the
/// junction's paved surface (m).
const RIM_REACH_M: f64 = 4.0;

/// The height for a point `p` beside a junction's paved surface, where a
/// rounded corner cuts across the inside of a sharp turn: the surface's at
/// its rim towards the junction's vertex `c` (`paved` gives the drawn
/// height, `None` off the surface), so that the ride has no step there.
fn rim_height(paved: impl Fn([f64; 2]) -> Option<f64>, p: [f64; 2], c: [f64; 2]) -> Option<f64> {
    const STEP_M: f64 = 0.25;
    let l = (c[0] - p[0]).hypot(c[1] - p[1]);
    let at = |m: f64| {
        let t = m / l;
        paved([p[0] + (c[0] - p[0]) * t, p[1] + (c[1] - p[1]) * t])
    };
    let mut off = 0.0;
    while off < l.min(RIM_REACH_M) {
        let on = (off + STEP_M).min(l);
        if let Some(mut h) = at(on) {
            let (mut a, mut b) = (off, on);
            for _ in 0..6 {
                let m = 0.5 * (a + b);
                match at(m) {
                    Some(v) => (h, b) = (v, m),
                    None => a = m,
                }
            }
            return Some(h);
        }
        off = on;
    }
    None
}

impl RidePath {
    /// A path starting `offset_m` along `edge` (from its `from` vertex),
    /// riding it forwards or backwards; the rider's distance there is
    /// `start_m`, and the first step gets index `first_index`.
    pub fn start(
        net: Arc<RoadNetwork>,
        edge: usize,
        offset_m: f64,
        forward: bool,
        start_m: f64,
        first_index: u64,
    ) -> Self {
        let len = net.geometry(edge).length();
        let offset = if len < 2.0 {
            if forward { 0.0 } else { len }
        } else if forward {
            offset_m.clamp(0.0, len - 1.0)
        } else {
            offset_m.clamp(1.0, len)
        };
        let seg = Segment::Edge {
            edge,
            from_m: offset,
            to_m: if forward { len } else { 0.0 },
        };
        Self::from_segments(net, &[seg], start_m, first_index)
            .expect("an edge segment is a valid start")
    }

    /// A path from a list of segments (e.g. received from the server).
    pub fn from_segments(
        net: Arc<RoadNetwork>,
        segments: &[Segment],
        start_m: f64,
        first_index: u64,
    ) -> Result<Self, String> {
        Self::from_segments_with(net, None, segments, start_m, first_index)
    }

    /// [`Self::from_segments`] with the off-road parts its
    /// [`Segment::Track`] steps ride (the route's, [`RoutePlan::tracks`]).
    pub fn from_segments_with(
        net: Arc<RoadNetwork>,
        tracks: Option<Arc<Vec<TrackPart>>>,
        segments: &[Segment],
        start_m: f64,
        first_index: u64,
    ) -> Result<Self, String> {
        let first = *segments.first().ok_or("a path needs a segment")?;
        // On an edge – or on an off-road part (a route that starts off the
        // road, 2.7 Q1 (b); a path trimmed to one).
        let part = match first {
            Segment::Edge { edge, .. } => {
                if edge >= net.graph().edges.len() {
                    return Err(format!("edge {edge} out of range"));
                }
                None
            }
            Segment::Track(i) => Some(
                tracks
                    .as_ref()
                    .and_then(|t| t.get(i as usize))
                    .ok_or_else(|| format!("off-road part {i} is not known"))?
                    .clone(),
            ),
            Segment::Turnaround(_) => return Err("a path starts on an edge".into()),
        };
        let mut step = make_step(&net, first, part.as_ref(), None, 0.0, start_m);
        step.rebuild(0.0);
        let mut path = Self {
            route: placeholder_route(),
            plan: None,
            tracks,
            net,
            first_index,
            steps: vec![step],
            by_edge: Vec::new(),
            starts: Vec::new(),
            junction: None,
            ring_rules: RingRules::default(),
        };
        for &s in &segments[1..] {
            path.push(s)?;
        }
        path.rebuild_route();
        Ok(path)
    }

    /// A path starting at the route's start and following it.
    pub fn on_route(
        net: Arc<RoadNetwork>,
        plan: Arc<RoutePlan>,
        start_m: f64,
        first_index: u64,
    ) -> Self {
        let first = plan.steps[0];
        Self::from_segments_with(
            net,
            Some(plan.tracks.clone()),
            &[first],
            start_m,
            first_index,
        )
        .expect("a route starts on an edge or its off-road part")
        .with_plan(Some(plan))
    }

    /// The same path with the rider's setting for roundabouts (spec 2.2.1
    /// *Off the roundabout*), in force all the way.
    pub fn with_ring_rule(mut self, rule: RingRule) -> Self {
        self.ring_rules = RingRules::new(rule);
        self.junction = None;
        self
    }

    /// The rider changed their setting for roundabouts: `rule` holds for
    /// those they enter by path step `from` or a later one.
    pub fn set_ring_rule(&mut self, rule: RingRule, from: u64) {
        self.ring_rules.set(rule, from);
        // The junction the path ends at has its default by the rule before.
        self.junction = None;
    }

    /// The setting for roundabouts in force ahead.
    pub fn ring_rule(&self) -> RingRule {
        self.ring_rules.latest()
    }

    /// The same path following `plan` (or none); whether each step is on
    /// the route is worked out from the steps.
    pub fn with_plan(self, plan: Option<Arc<RoutePlan>>) -> Self {
        self.with_plan_after(plan, None)
    }

    /// [`Self::with_plan`] going on from route state `before` (the state a
    /// path the rider rode before had where this one starts: a turn round,
    /// a join from the terrain; spec 5.2.1): riding a route edge from the
    /// step left at on rejoins it, the lap kept. `None`: from the route's
    /// start.
    pub fn with_plan_after(
        mut self,
        plan: Option<Arc<RoutePlan>>,
        before: Option<RouteState>,
    ) -> Self {
        self.assign_plan(plan, before, 0);
        self
    }

    /// Apply a saved position to the road under the rider in a full path
    /// reset. The trail before it may include miles ridden without a plan.
    pub fn with_plan_at(mut self, plan: Arc<RoutePlan>, before: RouteState, d: f64) -> Self {
        self.assign_plan(Some(plan), Some(before), self.step_index_at(d));
        self
    }

    fn assign_plan(
        &mut self,
        plan: Option<Arc<RoutePlan>>,
        before: Option<RouteState>,
        here: usize,
    ) {
        if let Some(p) = &plan {
            self.tracks = Some(p.tracks.clone());
        }
        self.plan = plan;
        self.junction = None;
        for step in &mut self.steps[..here] {
            step.route = before.unwrap_or(RouteState::Finished);
            step.plan_index = None;
        }
        let mut state = before;
        for i in here..self.steps.len() {
            let (after, index) = self.route_after(state, &self.steps[i].seg);
            self.steps[i].route = after;
            self.steps[i].plan_index = index;
            state = Some(after);
        }
    }

    /// Change guidance at the rider, abandoning even choices already built
    /// into the path ahead. Preserve the road under the wheels, its entry
    /// curve and the trail behind (including for reverse riding). A turning
    /// loop or an off-road connector needs its landing edge to finish.
    pub fn change_guidance(
        &mut self,
        d: f64,
        speed: f64,
        plan: Option<Arc<RoutePlan>>,
        before: Option<RouteState>,
        ring: RingRule,
    ) {
        let here = self.step_index_at(d);
        let last = (here..self.steps.len())
            .find(|&i| matches!(self.steps[i].seg, Segment::Edge { .. }))
            .unwrap_or(here);
        self.steps.truncate(last + 1);
        // A planned turn or a track can leave halfway along a road.
        // Without that turn the physical road runs to its vertex.
        if let Segment::Edge { edge, from_m, to_m } = self.steps[last].seg {
            let end = if to_m > from_m {
                self.net.geometry(edge).length()
            } else {
                0.0
            };
            if (end - to_m).abs() > 1e-6 {
                self.cut_last(edge, from_m, end);
            }
        }
        self.steps[last].rebuild(0.0);
        self.ring_rules = RingRules::new(ring);
        self.assign_plan(plan, before, here);
        // A restored course may leave this edge halfway along it. Only
        // take a connector if its departure is still ahead of the rider.
        let lap = match before {
            Some(RouteState::On { lap, .. } | RouteState::Off { lap, .. }) => lap,
            _ => 0,
        };
        if let Some(i) = self.steps[last].plan_index
            && let Some(Segment::Edge { to_m: exit, .. }) = self.ridden(i, lap)
            && let Segment::Edge { edge, from_m, to_m } = self.steps[last].seg
            && (exit - to_m).abs() > 1e-6
            && (exit - from_m).abs() < (to_m - from_m).abs()
            && self.steps[last].end_m() - (to_m - exit).abs() > d
        {
            self.cut_last(edge, from_m, exit);
        }
        self.rebuild_route();
        self.extend_at_speed(d, speed, &mut |j| j.default);
    }

    pub fn plan(&self) -> Option<&Arc<RoutePlan>> {
        self.plan.as_ref()
    }

    /// The path turned round at distance `d` (spec 5.2.1 *Wild mode rides
    /// in any direction*): a new path from where `d` lies on its edge,
    /// along the same edge the other way (also against a one-way road:
    /// wild mode rides anywhere), starting at distance `d` with the next
    /// step index, and extended with the default exits. The route goes
    /// on from where the rider was on it: riding it backwards is off the
    /// route (lap and the step left at kept), riding on to a later route
    /// edge in its direction rejoins it. `None` in a U-turn loop.
    pub fn turned_round(&self, d: f64) -> Option<RidePath> {
        let (edge, forward, offset) = self.locate(d)?;
        let mut path = RidePath::start(
            self.net.clone(),
            edge,
            offset,
            !forward,
            d,
            self.next_index(),
        )
        .with_plan_after(self.plan.clone(), self.route_state_before(d))
        .with_ring_rule(self.ring_rule());
        path.extend(d, &mut |j| j.default);
        Some(path)
    }

    /// Route state just before the step at path distance `d`: where a
    /// path started at `d` goes on from ([`Self::with_plan_after`]). `None`
    /// without a route.
    pub fn route_state_before(&self, d: f64) -> Option<RouteState> {
        let plan = self.plan.as_ref()?;
        let k = self.step_index_at(d);
        if k > 0 {
            return Some(self.steps[k - 1].route);
        }
        // The first known step: its state before from its own.
        let s = &self.steps[0];
        Some(match (s.plan_index, s.route) {
            (Some(i), RouteState::On { next, lap }) => RouteState::On {
                next: i,
                lap: if next == 0 && i + 1 == plan.steps.len() {
                    lap.saturating_sub(1)
                } else {
                    lap
                },
            },
            (Some(i), _) => RouteState::On { next: i, lap: 0 },
            (None, st) => st,
        })
    }

    /// Route state at the end of the known path (`None` without a route).
    pub fn route_state(&self) -> Option<RouteState> {
        self.plan.as_ref()?;
        Some(self.steps.last().expect("never empty").route)
    }

    /// Route state and progress at path distance `d`.
    pub fn route_progress(&self, d: f64) -> Option<RouteProgress> {
        let plan = self.plan.as_ref()?;
        let k = self.step_index_at(d);
        let s = &self.steps[k];
        let before = if k > 0 {
            self.steps[k - 1].route
        } else {
            s.route
        };
        let lap = match before {
            RouteState::On { lap, .. } | RouteState::Off { lap, .. } => lap,
            RouteState::Finished => 0,
        };
        let mut p = RouteProgress {
            on_route: s.plan_index.is_some(),
            finished: matches!(before, RouteState::Finished),
            lap,
            done_m: 0.0,
            length_m: plan.length_m(),
        };
        if let Some(i) = s.plan_index {
            let from = match plan.step(&self.net, i, lap) {
                Some(Segment::Edge { from_m, .. }) => from_m,
                _ => 0.0,
            };
            let along = match (plan.steps[i], self.locate(d)) {
                (Segment::Edge { .. }, Some((_, _, off))) => (off - from).abs(),
                // Along the part's own line: the rounded corner onto it
                // ends `trim_start` into it.
                (Segment::Track(t), _) => (d - s.start_m - s.fillet_len + s.trim_start)
                    .clamp(0.0, plan.track(t).map_or(0.0, |p| p.length_m)),
                _ => 0.0,
            };
            let start = if i == 0 { 0.0 } else { plan.start_of(i) };
            p.done_m = (start + along).min(plan.length_m());
        }
        Some(p)
    }

    /// The route step to ride next, if on the route.
    fn planned(&self) -> Option<Segment> {
        match self.steps.last()?.route {
            RouteState::On { next, lap } => self.ridden(next, lap),
            _ => None,
        }
    }

    /// Route step `i` of lap `lap` as the path rides it: the route's last
    /// step runs on to the edge's end, so the path ends at a vertex and
    /// free ride can continue after the finish.
    fn ridden(&self, i: usize, lap: u32) -> Option<Segment> {
        let plan = self.plan.as_ref()?;
        let mut s = plan.step(&self.net, i, lap)?;
        if i + 1 == plan.steps.len()
            && !plan.is_loop
            && let Segment::Edge { edge, from_m, to_m } = s
        {
            let len = self.net.geometry(edge).length();
            s = Segment::Edge {
                edge,
                from_m,
                to_m: if to_m >= from_m { len } else { 0.0 },
            };
        }
        Some(s)
    }

    /// Route state after riding `seg` from `prev` (`None`: the first step),
    /// and which route step `seg` rides.
    fn route_after(&self, prev: Option<RouteState>, seg: &Segment) -> (RouteState, Option<usize>) {
        let Some(plan) = &self.plan else {
            return (RouteState::Finished, None);
        };
        let advance = |i: usize, lap: u32| {
            if i + 1 < plan.steps.len() {
                RouteState::On { next: i + 1, lap }
            } else if plan.is_loop {
                RouteState::On {
                    next: 0,
                    lap: lap + 1,
                }
            } else {
                RouteState::Finished
            }
        };
        let rejoin = |from: usize, lap: u32| {
            if !matches!(seg, Segment::Edge { .. }) {
                return None;
            }
            (from..plan.steps.len())
                .find(|&i| rides(seg, &plan.steps[i]))
                .map(|i| (advance(i, lap), Some(i)))
        };
        match prev {
            // A route that starts off the road starts on its first part.
            None if matches!(seg, Segment::Track(_)) && rides(seg, &plan.steps[0]) => {
                (advance(0, 0), Some(0))
            }
            None => rejoin(0, 0).unwrap_or((RouteState::Off { left_at: 0, lap: 0 }, None)),
            Some(RouteState::On { next, lap }) => {
                if rides(seg, &plan.steps[next]) {
                    (advance(next, lap), Some(next))
                } else {
                    (RouteState::Off { left_at: next, lap }, None)
                }
            }
            Some(RouteState::Off { left_at, lap }) => {
                rejoin(left_at, lap).unwrap_or((RouteState::Off { left_at, lap }, None))
            }
            Some(RouteState::Finished) => (RouteState::Finished, None),
        }
    }

    pub fn network(&self) -> &Arc<RoadNetwork> {
        &self.net
    }

    /// The same path on `net`, a network grown from this one's by
    /// appending (a lean grid ride's next blocks, spec 4.7.4 *The
    /// browser's lean grid ride*): every edge index of the path names the
    /// same edge there, so the steps and their geometry are kept.
    pub fn rebased(&self, net: Arc<RoadNetwork>) -> Self {
        debug_assert!(net.graph().edges.len() >= self.net.graph().edges.len());
        Self {
            net,
            // The grown network may have more ways on where the path ends.
            junction: None,
            ..self.clone()
        }
    }

    /// The same path on `net`, the same network's graph moved by a rigid
    /// `frame` (the ride frame's rebase at a zone seam, spec 4.7.5 W1):
    /// the 3D cache of every step (its raw line, rounded corner and ridden
    /// points) and of its off-road parts moved, every distance, edge index
    /// and step kept – the rider rides on at the same path distance.
    pub fn mapped(&self, net: Arc<RoadNetwork>, frame: &crate::world_set::Frame) -> Self {
        debug_assert_eq!(net.graph().edges.len(), self.net.graph().edges.len());
        let old = self.net.clone();
        // An edge's end stays its end: its length on the moved network may
        // differ in the last bit, and `end_vertex` compares with it.
        let snap = |seg: &mut Segment| {
            if let Segment::Edge { edge, from_m, to_m } = seg {
                let (a, b) = (old.geometry(*edge).length(), net.geometry(*edge).length());
                for m in [from_m, to_m] {
                    if *m >= a {
                        *m = b;
                    }
                }
            }
        };
        let mut out = Self {
            net: net.clone(),
            junction: None,
            ..self.clone()
        };
        for s in &mut out.steps {
            snap(&mut s.seg);
        }
        let map = |v: &mut Vec<[f64; 3]>| {
            for p in v.iter_mut() {
                *p = frame.apply3(*p);
            }
        };
        for s in &mut out.steps {
            map(&mut s.fillet);
            map(&mut s.raw);
            map(&mut s.points);
        }
        let map_parts = |t: &Arc<Vec<TrackPart>>| -> Arc<Vec<TrackPart>> {
            Arc::new(
                t.iter()
                    .map(|part| {
                        let mut part = part.clone();
                        for p in &mut part.points {
                            *p = frame.apply3(*p);
                        }
                        part
                    })
                    .collect(),
            )
        };
        out.tracks = self.tracks.as_ref().map(map_parts);
        // The route's off-road parts too: the steps appended later come
        // from them (and the edges' from the moved network).
        if let Some(plan) = &self.plan {
            let mut plan = RoutePlan::clone(plan);
            for seg in &mut plan.steps {
                snap(seg);
            }
            plan.tracks = match (&self.tracks, &out.tracks) {
                (Some(old), Some(new)) if Arc::ptr_eq(old, &plan.tracks) => new.clone(),
                _ => map_parts(&plan.tracks),
            };
            out.plan = Some(Arc::new(plan));
        }
        out.route = self.route.mapped(frame, None);
        out
    }

    /// The edges of the kept steps (a lean ride's paths pin their blocks:
    /// spec 4.7.5 E2, [`crate::grid::part::GraphPart::blocks_of_edges`]).
    pub fn edges(&self) -> impl Iterator<Item = usize> + '_ {
        self.steps.iter().filter_map(|s| match s.seg {
            Segment::Edge { edge, .. } => Some(edge),
            _ => None,
        })
    }

    /// Index of the oldest step kept.
    pub fn first_index(&self) -> u64 {
        self.first_index
    }

    /// Index the next appended step will get.
    pub fn next_index(&self) -> u64 {
        self.first_index + self.steps.len() as u64
    }

    /// The segments from step `index` on (for sending the path).
    pub fn segments_from(&self, index: u64) -> Vec<Segment> {
        let from = index.saturating_sub(self.first_index) as usize;
        self.steps.iter().skip(from).map(|s| s.seg).collect()
    }

    /// Path distance where step `index` starts.
    pub fn step_start_m(&self, index: u64) -> Option<f64> {
        let i = index.checked_sub(self.first_index)? as usize;
        self.steps.get(i).map(|s| s.start_m)
    }

    /// Path distance where the known path ends.
    pub fn end_m(&self) -> f64 {
        self.steps.last().expect("never empty").end_m()
    }

    /// Path distance where the kept part starts.
    pub fn begin_m(&self) -> f64 {
        self.steps[0].start_m
    }

    /// The geometry of the kept part as a route (distance 0 = [`Self::begin_m`]).
    pub fn route(&self) -> &Route {
        &self.route
    }

    /// The vertex the path ends at, if it ends at one.
    pub fn end_vertex(&self) -> Option<VertexId> {
        let last = self.steps.last()?;
        let Segment::Edge { edge, to_m, .. } = last.seg else {
            return None;
        };
        let len = self.net.geometry(edge).length();
        let e = self.net.edge(edge);
        if to_m <= 0.0 {
            Some(e.from)
        } else if to_m >= len {
            Some(e.to)
        } else {
            None
        }
    }

    /// Takes back the exit locked at junction `vertex`, the first one the
    /// path reaches ahead of `rider_m` (spec 6.2.1 P2, a late junction
    /// choice): the steps after the one arriving there are dropped, so the
    /// next extension locks the junction again. Returns the index of the
    /// first dropped step and the junction's path distance; `None` when
    /// the path does not lock that junction ahead of the rider.
    pub fn unlock_junction(&mut self, vertex: VertexId, rider_m: f64) -> Option<(u64, f64)> {
        let from = self.step_index_at(rider_m);
        let i = (from..self.steps.len().saturating_sub(1))
            .find(|&i| self.step_end_vertex(&self.steps[i]) == Some(vertex))?;
        self.steps.truncate(i + 1);
        self.steps[i].rebuild(0.0);
        self.rebuild_route();
        Some((self.first_index + i as u64 + 1, self.end_m()))
    }

    /// The junctions the kept path rides through with an exit locked
    /// after them (oldest first): each one as the rider meets it (its
    /// default without a route), the path distance where the step
    /// arriving there ends (before the rounded corner, so it differs
    /// with the exit), the exit the path takes there and the edge (and
    /// direction) it arrives on. Used to tell which junction's exit a path change at
    /// the rider changed, and which exit a server took at a junction a
    /// late choice was meant for (spec 6.2.1 P2, *A refused choice is
    /// logged*).
    pub fn junctions_locked(&self) -> Vec<(Junction, f64, usize, (usize, bool))> {
        let mut out = Vec::new();
        for (i, w) in self.steps.windows(2).enumerate() {
            let (a, b) = (&w[0], &w[1]);
            let Some(v) = self.step_end_vertex(a) else {
                continue;
            };
            let (Segment::Edge { edge, .. }, Segment::Edge { edge: next, .. }) = (a.seg, b.seg)
            else {
                continue;
            };
            let (forward, next_forward) = (a.forward(), b.forward());
            let heading = self
                .net
                .arriving_direction(edge, forward, ARRIVAL_HEADING_M);
            let ride = self.ring_ride(i);
            let Some(j) = self
                .net
                .junction_by(v, Some((edge, forward)), heading, &ride)
            else {
                continue;
            };
            let Some(taken) = j
                .exits
                .iter()
                .position(|e| e.edge == next && e.forward == next_forward)
            else {
                continue;
            };
            out.push((j, a.end_m(), taken, (edge, forward)));
        }
        out
    }

    /// The vertex a step ends at, if it ends at one.
    fn step_end_vertex(&self, s: &Step) -> Option<VertexId> {
        let Segment::Edge { edge, to_m, .. } = s.seg else {
            return None;
        };
        let len = self.net.geometry(edge).length();
        let e = self.net.edge(edge);
        if to_m <= 0.0 {
            Some(e.from)
        } else if to_m >= len {
            Some(e.to)
        } else {
            None
        }
    }

    /// The edge (and direction) the path ends on.
    pub fn arrival(&self) -> Option<(usize, bool)> {
        let last = self.steps.last()?;
        match last.seg {
            Segment::Edge { edge, .. } => Some((edge, last.forward())),
            Segment::Turnaround(_) | Segment::Track(_) => None,
        }
    }

    /// How the rider came onto a roundabout, where step `i` rides its ring
    /// (spec 2.2.1 rule 0), and the setting they leave it by: the one in
    /// force at the step they entered by, so a change never sends them
    /// round again. No entry off a ring, for a rider who started on it,
    /// and once they are more than [`RING_MAX_M`] past it (laps of their
    /// own choice): the server and the prediction, which drop the steps
    /// behind the rider at different moments ([`KEEP_BEHIND_M`]), both
    /// still have the steps up to there.
    fn ring_ride(&self, i: usize) -> RingRide {
        let index = |k: usize| self.first_index + k as u64;
        let ride = |entry, rule_at: u64, visit: u64| RingRide {
            entry,
            rule: self.ring_rules.at(rule_at),
            visit,
        };
        let ridden = |s: &Step| match s.seg {
            Segment::Edge { edge, .. } => Some((edge, s.forward())),
            _ => None,
        };
        let ring = ridden(&self.steps[i]).and_then(|(e, f)| self.net.ring_of(e, f));
        let Some(ring) = ring else {
            return ride(None, index(i), index(i));
        };
        let end = self.steps[i].end_m();
        for (k, s) in self.steps[..i].iter().enumerate().rev() {
            if end - s.end_m() > RING_MAX_M {
                return ride(None, index(i), u64::MAX);
            }
            match ridden(s) {
                Some((e, f)) if ring.has(e, f) => {}
                Some(road) => return ride(Some(road), index(k), index(k)),
                // Turned round on it: a start there.
                None => return ride(None, index(k + 1), index(k + 1)),
            }
        }
        // The path starts on the ring – or its steps before were dropped.
        if end - self.begin_m() > RING_MAX_M {
            return ride(None, index(i), u64::MAX);
        }
        ride(None, self.first_index, self.first_index)
    }

    /// The junction where the path ends (two or more exits) and its path
    /// distance; the next decision (spec §2.2.1: only the next junction is
    /// active).
    pub fn next_junction(&self) -> Option<(Junction, f64)> {
        if let Some(j) = self.known_junction() {
            return Some((j.clone(), self.end_m()));
        }
        let v = self.end_vertex()?;
        let (edge, forward) = self.arrival()?;
        let heading = self
            .net
            .arriving_direction(edge, forward, ARRIVAL_HEADING_M);
        let ride = self.ring_ride(self.steps.len() - 1);
        let mut j = self
            .net
            .junction_by(v, Some((edge, forward)), heading, &ride)?;
        // Route mode: the route's exit is the default (spec §2.2.1).
        if let Some(Segment::Edge { edge, from_m, to_m }) = self.planned()
            && let Some(i) = j
                .exits
                .iter()
                .position(|e| e.edge == edge && e.forward == (to_m >= from_m))
        {
            j.default = i;
            j.route = Some(i);
        }
        Some((j, self.end_m()))
    }

    /// The off-road part `i` of the route, if the path knows it.
    pub fn track_part(&self, i: u32) -> Option<&TrackPart> {
        self.tracks.as_ref()?.get(i as usize)
    }

    /// The off-road part under path distance `d`: (part, metres along it).
    pub fn off_road_at(&self, d: f64) -> Option<(&TrackPart, f64)> {
        let s = self.step_at(d);
        let Segment::Track(i) = s.seg else {
            return None;
        };
        Some((self.track_part(i)?, (d - s.start_m).max(0.0)))
    }

    /// The next off-road part from path distance `d` on (the one under `d`
    /// too): (path distance where it starts, its length).
    pub fn off_road_ahead(&self, d: f64) -> Option<(f64, f64)> {
        self.steps[self.step_index_at(d)..]
            .iter()
            .find_map(|s| match s.seg {
                Segment::Track(_) if s.end_m() > d => Some((s.start_m, s.len_m)),
                _ => None,
            })
    }

    /// Appends a segment.
    fn push(&mut self, seg: Segment) -> Result<(), String> {
        if let Segment::Edge { edge, .. } = seg
            && edge >= self.net.graph().edges.len()
        {
            return Err(format!("edge {edge} out of range"));
        }
        let part = match seg {
            Segment::Track(i) => Some(
                self.track_part(i)
                    .ok_or_else(|| format!("off-road part {i} is not known"))?
                    .clone(),
            ),
            _ => None,
        };
        let prev = self.steps.last().expect("never empty");
        let mut step = make_step(&self.net, seg, part.as_ref(), Some(prev), 0.0, 0.0);
        // Round the corner when both are roads (or off-road parts) and
        // they really turn.
        let both_edges =
            !matches!(prev.seg, Segment::Turnaround(_)) && !matches!(seg, Segment::Turnaround(_));
        let theta = signed_angle(prev.raw_end_dir(), step.raw_start_dir());
        let t = if both_edges && theta.abs() > 3f64.to_radians() {
            let avail_prev = (prev.raw_len() - prev.trim_start) * 0.45;
            (FILLET_RADIUS_M * (theta.abs() / 2.0).min(1.4).tan())
                .min(MAX_FILLET_TRIM_M)
                .min(avail_prev)
                .min(step.raw_len() * 0.45)
                .max(0.0)
        } else {
            0.0
        };
        if t > 0.05 {
            let p0 = point_at(&prev.raw, &prev.raw_cum, prev.raw_len() - t);
            let corner = *prev.raw.last().expect("raw has points");
            let p2 = point_at(&step.raw, &step.raw_cum, t);
            step.fillet = bezier(p0, corner, p2);
            // Its heights: `blend_corner_heights`.
            step.fillet_len = polyline_len(&step.fillet);
            step.trim_start = t;
        }
        let n = self.steps.len();
        self.steps[n - 1].rebuild(step.trim_start);
        step.start_m = self.steps[n - 1].end_m();
        step.rebuild(0.0);
        (step.route, step.plan_index) = self.route_after(Some(self.steps[n - 1].route), &seg);
        self.steps.push(step);
        Ok(())
    }

    /// Spreads the climb of each rounded corner over up to
    /// [`CORNER_BLEND_M`] of road before and after it: the corner is
    /// shorter than the 2t metres of road it replaces but climbs as much,
    /// so on its own it would be up to twice as steep as the road (at a
    /// hairpin). In the window the path position maps linearly onto the
    /// road position (road length 2t + 2X onto path length L + 2X) and
    /// takes the road's height there; outside it nothing changes. A pure
    /// function of the steps, like the rest of the path.
    fn blend_corner_heights(&self, pts: &mut [[f64; 3]]) {
        let cum = cumulative(pts);
        let base = self.steps[0].start_m;
        for k in 1..self.steps.len() {
            let (prev, step) = (&self.steps[k - 1], &self.steps[k]);
            let (t, l) = (step.trim_start, step.fillet_len);
            if l < 0.05 || t < 0.05 {
                continue;
            }
            // Inside a junction surface the corner takes its heights
            // (`junction_heights`).
            if self
                .start_vertex(step)
                .is_some_and(|v| self.net.junctions().patch(self.net.graph(), v).is_some())
            {
                continue;
            }
            let prev_body = prev.len_m - prev.fillet_len;
            let step_body = step.len_m - l;
            let x = CORNER_BLEND_M
                .min(prev_body / 2.0)
                .min(step_body / 2.0)
                .max(0.0);
            let (from, to) = (step.start_m - base - x, step.start_m - base + l + x);
            let scale = (2.0 * t + 2.0 * x) / (l + 2.0 * x);
            let road = |a: f64| {
                if a < 0.0 {
                    point_at(&prev.raw, &prev.raw_cum, prev.raw_len() + a)[1]
                } else {
                    point_at(&step.raw, &step.raw_cum, a)[1]
                }
            };
            let lo = cum.partition_point(|&c| c <= from);
            for i in lo..pts.len() {
                if cum[i] >= to {
                    break;
                }
                pts[i][1] = road(-t - x + (cum[i] - from) * scale);
            }
        }
    }

    /// The vertex a step starts at (its edge's end), if it starts at one.
    fn start_vertex(&self, step: &Step) -> Option<usize> {
        let Segment::Edge { edge, from_m, .. } = step.seg else {
            return None;
        };
        let e = self.net.edge(edge);
        if from_m < 1e-6 {
            Some(e.from.0 as usize)
        } else if (from_m - self.net.geometry(edge).length()).abs() < 1e-6 {
            Some(e.to.0 as usize)
        } else {
            None
        }
    }

    /// The road a path distance `d` is on: the edge and the metres from its
    /// `from` vertex; with the vertex while `d` is in a rounded corner.
    /// The corner replaces `t` metres of the road before the vertex and `t`
    /// metres of the road after it: its first half is on the one, its
    /// second half on the other. (Until 2026-12-21 the whole corner was
    /// taken for the point `t` metres along the road after it: on the way
    /// into a road that climbs away from the junction the rider was lifted
    /// to that point's height, metres above the drawn road.)
    fn road_at(&self, d: f64) -> Option<(usize, f64, Option<usize>)> {
        let k = self.step_index_at(d);
        let st = &self.steps[k];
        let on = |st: &Step, along: f64| match st.seg {
            Segment::Edge { edge, from_m, .. } => Some((
                edge,
                if st.forward() {
                    from_m + along
                } else {
                    from_m - along
                },
            )),
            _ => None,
        };
        let into = d - st.start_m;
        if into >= st.fillet_len {
            let (e, s) = on(st, into - st.fillet_len + st.trim_start)?;
            return Some((e, s, None));
        }
        let v = self.start_vertex(st);
        let t = st.trim_start * (2.0 * into.max(0.0) / st.fillet_len - 1.0);
        let prev = k.checked_sub(1).map(|k| &self.steps[k]);
        let (e, s) = match prev {
            Some(p) if t < 0.0 => on(p, p.raw_len() + t)?,
            _ => on(st, t.max(0.0))?,
        };
        Some((e, s, v))
    }

    /// The drawn junction surface at `p` (x, z) for path distance `d`
    /// (spec §4.8.8): a stored place's surface (4.8.10 W2c (2b-3)), in a
    /// rounded corner the patch of its vertex, on an
    /// edge the patch or a side road's blend; `None` where the road's own
    /// profile applies.
    fn junction_height_at(&self, d: f64, p: [f64; 2]) -> Option<f64> {
        let (edge, s, corner) = self.road_at(d)?;
        // A stored place's surface first (spec 4.8.10 W2c (2b-3)): the
        // one field the place is drawn with.
        if let Some(v) = corner {
            // The corner's points lie beside the road they are taken for:
            // its own surfaces only.
            return self
                .paved_height(edge, s, v, p)
                .or_else(|| self.net.own_height(edge, s, p));
        }
        let own = self.net.own_height(edge, s, p);
        let from = own.unwrap_or_else(|| self.net.strip_height(edge, s, p));
        let Some(h) = self.net.over_height(edge, s, p, from) else {
            return own;
        };
        // A bigger way's ground ([`crate::network::over`]) begins evenly
        // behind a corner, too.
        let k = self.step_index_at(d);
        let st = &self.steps[k];
        let behind = if st.fillet_len > 0.0 {
            d - st.start_m - st.fillet_len
        } else {
            f64::INFINITY
        };
        let before = (self.steps.get(k + 1))
            .filter(|n| n.fillet_len > 0.0)
            .map_or(f64::INFINITY, |n| n.start_m - d);
        let t = (behind.min(before) / crate::network::over::TURN_M).clamp(0.0, 1.0);
        Some(from + (h - from) * t * t * (3.0 - 2.0 * t))
    }

    /// The paved surface of the junction at vertex `v` at `p`: a stored
    /// place's or the patch's.
    fn paved_height(&self, edge: usize, s: f64, v: usize, p: [f64; 2]) -> Option<f64> {
        let (g, js) = (self.net.graph(), self.net.junctions());
        js.place_height(g, edge, s, p)
            .or_else(|| js.patch_height(g, v, p))
    }

    /// The height drawn at `p` in the rounded corner at path distance `d`
    /// (`None` outside corners): the junction's paved surface, the strips
    /// of its two roads, or beside them the rim of the paved surface. For
    /// what stands there only – the ridden profile keeps its even gradient
    /// through the corner ([`Self::junction_height_at`]).
    fn corner_height_at(&self, d: f64, p: [f64; 2]) -> Option<f64> {
        let (edge, s, corner) = self.road_at(d)?;
        let v = corner?;
        let paved = |p| self.paved_height(edge, s, v, p);
        paved(p)
            .or_else(|| self.corner_strip_height(d, p))
            .or_else(|| rim_height(paved, p, self.net.graph().vertices[v]))
    }

    /// In a rounded corner: the drawn road at `p` where `p` is on one of
    /// the two roads outside the junctions' patches and the stored places'
    /// runs (there an edge has no strip of its own); the higher one where
    /// both are.
    fn corner_strip_height(&self, d: f64, p: [f64; 2]) -> Option<f64> {
        let (g, js) = (self.net.graph(), self.net.junctions());
        self.corner_edges(d)
            .filter_map(|edge| {
                let geo = self.net.geometry(edge);
                let half = 0.5 * self.net.edge(edge).width_m;
                let (s, off) = geo.nearest_s(p);
                let [m0, m1] = js.mouths(g, edge);
                let own_strip = off <= half + 0.02
                    && s >= m0
                    && s <= geo.length() - m1
                    && js.place_run_at(edge, s).is_none();
                own_strip
                    .then(|| {
                        js.drawn_height(g, edge, s, p)
                            .or_else(|| geo.strip_at(half, s, p))
                    })
                    .flatten()
            })
            .max_by(f64::total_cmp)
    }

    /// The edges on both sides of the rounded corner at path distance `d`.
    fn corner_edges(&self, d: f64) -> impl Iterator<Item = usize> + '_ {
        let k = self.step_index_at(d);
        [k.checked_sub(1), Some(k)]
            .into_iter()
            .flatten()
            .filter_map(|k| match self.steps[k].seg {
                Segment::Edge { edge, .. } => Some(edge),
                _ => None,
            })
    }

    /// The height of the strips drawn at `p` (x, z) for path distance `d`,
    /// where no junction surface is: the edge's; in a rounded corner the
    /// higher one of the two roads' whose strips meet there.
    fn strips_height_at(&self, d: f64, p: [f64; 2]) -> Option<f64> {
        let (edge, s, corner) = self.road_at(d)?;
        if corner.is_none() {
            let half = 0.5 * self.net.edge(edge).width_m;
            return Some(self.net.geometry(edge).strip_height(half, s, p));
        }
        self.corner_edges(d)
            .filter_map(|edge| {
                let g = self.net.geometry(edge);
                let (s, off) = g.nearest_s(p);
                let half = 0.5 * self.net.edge(edge).width_m;
                (off <= half + 0.5)
                    .then(|| g.strip_at(half, s, p))
                    .flatten()
            })
            .max_by(f64::total_cmp)
    }

    /// The path's points with the heights of the junction surfaces, ~1 m
    /// apart where those apply (their surfaces are not straight between
    /// the road's points): the ridden height is the drawn one.
    fn junction_heights(&self, pts: Vec<[f64; 3]>) -> Vec<[f64; 3]> {
        if pts.len() < 2 {
            return pts;
        }
        let cum = cumulative(&pts);
        let base = self.steps[0].start_m;
        let at = |d: f64, q: [f64; 3]| self.junction_height_at(base + d, [q[0], q[2]]);
        let mut out: Vec<[f64; 3]> = Vec::with_capacity(pts.len());
        // The same endpoint belongs to both adjacent segments and to
        // the route itself. Look up its surface only once, including a
        // miss. No midpoint is needed on an already short segment.
        let mut previous_on_junction = false;
        for i in 0..pts.len() {
            let q = pts[i];
            let height = at(cum[i], q);
            if i > 0 && cum[i] - cum[i - 1] > JUNCTION_STEP_M {
                let (a, len) = (pts[i - 1], cum[i] - cum[i - 1]);
                let midpoint_on_junction = || {
                    let mid = std::array::from_fn(|k| 0.5 * (a[k] + q[k]));
                    at(cum[i - 1] + 0.5 * len, mid).is_some()
                };
                if previous_on_junction || height.is_some() || midpoint_on_junction() {
                    let n = (len / JUNCTION_STEP_M).ceil() as usize;
                    for k in 1..n {
                        let f = k as f64 / n as f64;
                        let mut r: [f64; 3] = std::array::from_fn(|c| a[c] + (q[c] - a[c]) * f);
                        if let Some(h) = at(cum[i - 1] + len * f, r) {
                            r[1] = h;
                        }
                        out.push(r);
                    }
                }
            }
            previous_on_junction = height.is_some();
            let mut r = q;
            if let Some(h) = height {
                r[1] = h;
            }
            out.push(r);
        }
        out
    }

    /// Appends `segments` one after the other; the index holds for the
    /// steps appended also when one of them is refused.
    fn push_all(&mut self, segments: &[Segment]) -> Result<(), String> {
        for &s in segments {
            if let Err(e) = self.push(s) {
                self.index_steps();
                return Err(e);
            }
        }
        Ok(())
    }

    /// Works out what the ride asks of the steps on every tick (realism
    /// plan O11): which edge is ridden where, each step's slow-down and
    /// riding line. After every change of the steps, before anything asks
    /// where a distance lies.
    fn index_steps(&mut self) {
        self.junction = None;
        self.starts.clear();
        self.starts.extend(self.steps.iter().map(|s| s.start_m));
        self.by_edge.clear();
        for i in 0..self.steps.len() {
            let s = &self.steps[i];
            if let Segment::Edge { edge, .. } = s.seg {
                self.by_edge.push((edge, i));
            }
            let (slow, line_m) = (self.step_slow(s), self.step_layout(s).line());
            let eased_m = crate::riding_line::eased(&[line_m; crate::riding_line::WINDOW]);
            let s = &mut self.steps[i];
            (s.slow, s.line_m, s.eased_m) = (slow, line_m, eased_m);
        }
        self.by_edge.sort_unstable();
    }

    /// The speed a step asks for where it starts – a U-turn loop, a sharp
    /// turn or a tight junction corner into it – and the length it holds
    /// for; `None`: nothing to slow down for.
    fn step_slow(&self, s: &Step) -> Option<(f64, f64)> {
        match s.seg {
            Segment::Turnaround(_) => Some((
                uturn_speed(uturn_radius(self.net.edge(s.edge).width_m)),
                s.len_m,
            )),
            Segment::Edge { .. } | Segment::Track(_) if s.entry_angle_deg.abs() > SHARP_DEG => {
                Some((SHARP_TURN_SPEED_MPS, s.fillet_len))
            }
            Segment::Edge { .. } | Segment::Track(_)
                if s.entry_angle_deg.abs() > CORNER_DEG && s.trim_start > 0.0 =>
            {
                // Radius of the rounded corner, at most CORNER_LATERAL_MPS2.
                let half = (s.entry_angle_deg.abs().to_radians() / 2.0).tan();
                let r = (s.trim_start / half.max(1e-3)).max(1.0);
                let v = (CORNER_LATERAL_MPS2 * r).sqrt().max(SHARP_TURN_SPEED_MPS);
                Some((v, s.fillet_len))
            }
            _ => None,
        }
    }

    /// Whether the road of a step is narrower somewhere for a wall beside it
    /// ([`crate::junction::ledge`]): its line then changes along the step.
    fn beside_a_wall(&self, s: &Step) -> bool {
        matches!(s.seg, Segment::Edge { edge, .. } if self.net.beside_a_wall(edge))
    }

    /// The road of a step as the riding line needs it (whole: what a wall
    /// takes of it is [`Track::line_layout`]'s).
    fn step_layout(&self, s: &Step) -> crate::riding_line::RoadLayout {
        if matches!(s.seg, Segment::Track(_)) {
            return crate::riding_line::RoadLayout::two_way(TRACK_WIDTH_M);
        }
        let e = self.net.edge(s.edge);
        let mut l = crate::riding_line::RoadLayout::of_edge(e, self.net.keep_left);
        // A one-way edge ridden against its direction (a U-turn's way
        // back; `oneway:bicycle=no` edges are two-way in the graph) is
        // ridden as a two-way road.
        if let crate::riding_line::WayKind::Road { one_way: true } = l.kind
            && !e.oneway.allows(s.forward())
        {
            l.kind = crate::riding_line::WayKind::Road { one_way: false };
        }
        l
    }

    fn rebuild_route(&mut self) {
        self.index_steps();
        let mut pts: Vec<[f64; 3]> = Vec::new();
        for s in &self.steps {
            let skip = usize::from(!pts.is_empty());
            pts.extend(s.points.iter().skip(skip));
        }
        self.blend_corner_heights(&mut pts);
        let pts = self.junction_heights(pts);
        let width = self.net.edge(self.steps[0].edge).width_m;
        self.route = Route::from_points("free-ride", "Free ride", pts, false, width)
            .unwrap_or_else(|_| placeholder_route_at(self.steps[0].points[0]));
    }

    /// [`Self::extend_at_speed`] for a rider standing still (lock point
    /// [`LOCK_M`] before the junction).
    pub fn extend(
        &mut self,
        rider_m: f64,
        choose: &mut dyn FnMut(&Junction) -> usize,
    ) -> Option<u64> {
        self.extend_at_speed(rider_m, 0.0, choose)
    }

    /// Extends the path for a rider at `rider_m` riding at `speed`: through
    /// plain road continuations up to [`HORIZON_M`] ahead, with a U-turn at
    /// dead ends and the region border, and at the lock point of the next
    /// junction ([`lock_distance`] before it) with the exit `choose`
    /// returns (an index into its exits). Returns the index of the first
    /// step that changed, if any.
    pub fn extend_at_speed(
        &mut self,
        rider_m: f64,
        speed: f64,
        choose: &mut dyn FnMut(&Junction) -> usize,
    ) -> Option<u64> {
        self.extend_locking(rider_m, speed, 0.0, choose).0
    }

    /// [`Self::extend_at_speed`], locking `lead_m` earlier (a client's
    /// prediction locks a little before the server, so its choice reaches
    /// the server in time), and returning the junctions locked. `choose`
    /// is asked for the exit chosen now – also before the lock point, to
    /// find that exit's lock point ([`exit_lock_distance`]) – so it must
    /// not change anything.
    pub fn extend_locking(
        &mut self,
        rider_m: f64,
        speed: f64,
        lead_m: f64,
        choose: &mut dyn FnMut(&Junction) -> usize,
    ) -> (Option<u64>, Vec<VertexId>) {
        let (changed, locked) = self.extend_steps(rider_m, speed, lead_m, choose);
        if changed.is_some() {
            self.rebuild_extended();
        }
        (changed, locked)
    }

    /// [`Self::extend_locking`] without the geometry of the new steps
    /// ([`Self::rebuild_route`], over the whole path: the costly part).
    fn extend_steps(
        &mut self,
        rider_m: f64,
        speed: f64,
        lead_m: f64,
        choose: &mut dyn FnMut(&Junction) -> usize,
    ) -> (Option<u64>, Vec<VertexId>) {
        // Most ticks: the path ends at a junction whose lock point is
        // still ahead. (`choose` is asked once for each junction.)
        let mut asked = None;
        if let Some(j) = self.known_junction() {
            let at = self.end_m();
            if rider_m + lead_m < at - lock_distance(speed) {
                return (None, Vec::new());
            }
            let i = choose(j);
            let angle = j.exits[i.min(j.exits.len() - 1)].angle_deg;
            if rider_m + lead_m < at - exit_lock_distance(speed, angle) {
                return (None, Vec::new());
            }
            asked = Some(i);
        }
        self.junction = None;
        let mut locked = Vec::new();
        let mut changed: Option<u64> = None;
        // The junction it ends at, once only its decision goes on.
        let mut reached = None;
        let mut undecided;
        fn mark(i: u64, c: &mut Option<u64>) {
            *c = Some(c.map_or(i, |c| c.min(i)));
        }
        loop {
            // Plain continuations and road ends.
            undecided = false;
            while self.end_m() - rider_m < HORIZON_M {
                // On a route: its next step, unless that is a junction
                // decision (taken at the lock point below) – or it leaves
                // the tiles on the device while the world is offline.
                if let Some(Segment::Edge { edge, .. }) = self.planned()
                    && !self.net.edge_cached(edge)
                    && self.end_vertex().is_some()
                {
                    let first = self.turn_at_end(rider_m, TurnReason::Uncached);
                    mark(first, &mut changed);
                    continue;
                }
                if let Some(seg) = self.planned() {
                    match self.planned_action(seg) {
                        Planned::Push => {
                            mark(self.next_index(), &mut changed);
                            self.push(seg).expect("valid edge");
                            continue;
                        }
                        Planned::Turn => {
                            let first = self.turn_here(rider_m);
                            mark(first, &mut changed);
                            continue;
                        }
                        Planned::Junction => {
                            undecided = true;
                            break;
                        }
                        // Not reachable from here: free ride (off the route).
                        Planned::Mismatch => {}
                    }
                }
                // After a finish in the field (2.7 Q1 (b)): a U-turn there
                // and back over the part to the road, then free ride.
                if let Some(first) = self.return_from_field() {
                    mark(first, &mut changed);
                    continue;
                }
                let (Some(v), Some((edge, forward))) = (self.end_vertex(), self.arrival()) else {
                    break;
                };
                let heading = self
                    .net
                    .arriving_direction(edge, forward, ARRIVAL_HEADING_M);
                let exits = self.net.exits(v, Some((edge, forward)), heading);
                match exits.len() {
                    0 => {
                        let reason =
                            if self
                                .net
                                .exits_beyond_cache(v, Some((edge, forward)), heading)
                            {
                                TurnReason::Uncached
                            } else if self.net.at_built_edge(v) {
                                TurnReason::BuiltEdge
                            } else if self.net.graph().boundary_vertices.contains(&v) {
                                TurnReason::Boundary
                            } else {
                                TurnReason::DeadEnd
                            };
                        let first = self.turn_at_end(rider_m, reason);
                        mark(first, &mut changed);
                    }
                    1 => {
                        mark(self.next_index(), &mut changed);
                        let e = &exits[0];
                        self.push(Segment::whole(&self.net, e.edge, e.forward))
                            .expect("valid edge");
                    }
                    _ => {
                        undecided = true;
                        break;
                    }
                }
            }
            // The lock point of the next junction: that of the exit
            // chosen now.
            let Some((j, at)) = self.next_junction() else {
                break;
            };
            // Not asked before the earliest lock point (that of a turn).
            if rider_m + lead_m < at - lock_distance(speed) {
                reached = undecided.then_some(j);
                break;
            }
            let i = asked.take().unwrap_or_else(|| choose(&j));
            let i = i.min(j.exits.len() - 1);
            if rider_m + lead_m < at - exit_lock_distance(speed, j.exits[i].angle_deg) {
                reached = undecided.then_some(j);
                break;
            }
            locked.push(j.vertex);
            mark(self.next_index(), &mut changed);
            let e = &j.exits[i];
            // The route's step (it may end part-way along the edge).
            let seg = match self.planned() {
                Some(p @ Segment::Edge { edge, from_m, to_m })
                    if Some(i) == j.route && edge == e.edge && (to_m >= from_m) == e.forward =>
                {
                    p
                }
                _ => Segment::whole(&self.net, e.edge, e.forward),
            };
            self.push(seg).expect("valid edge");
        }
        // Offline the ways on depend on the tiles on the device.
        self.junction = reached
            .filter(|_| self.net.cached_area().is_none())
            .map(Arc::new);
        (changed, locked)
    }

    /// [`Self::rebuild_route`] after [`Self::extend_steps`]: the junction it
    /// found at the end stays known.
    fn rebuild_extended(&mut self) {
        let junction = self.junction.take();
        self.rebuild_route();
        self.junction = junction;
    }

    /// The junction the path ends at, when it is known from the last
    /// extension that nothing but its decision goes on from here: then
    /// [`Self::extend_locking`] only has to look at its lock point. Not
    /// kept while the world is offline, where the ways on depend on the
    /// tiles on the device.
    fn known_junction(&self) -> Option<&Junction> {
        let j = self.junction.as_deref()?;
        self.net.cached_area().is_none().then_some(j)
    }

    /// The most likely path ahead of a rider at `rider_m`, reaching at
    /// least `ahead_m` beyond them where the road graph allows – for the
    /// HUD look-ahead (average gradient, elevation profile; spec §3.2). The
    /// real path ends at the next undecided junction, so this extends a
    /// copy as if the rider rode on: at that junction with exit `first`
    /// (the rider's current choice, an index into its exits; `None` = the
    /// default), at later ones with the default exit (route mode: the
    /// route's exit), and with the automatic U-turns at dead ends and the
    /// region border. `None` when the path already reaches far enough (use
    /// it as it is). The copy is display-only: never sent or ridden.
    pub fn preview(&self, rider_m: f64, ahead_m: f64, first: Option<usize>) -> Option<RidePath> {
        let want = rider_m + ahead_m;
        if self.end_m() >= want {
            return None;
        }
        let mut path = self.clone();
        let mut first = first;
        // The geometry once at the end, not after every junction (28 ms a
        // preview in Vaduz, spec 11.4.2 *Upload pacing*).
        let mut any = false;
        for _ in 0..PREVIEW_MAX_STEPS {
            if path.end_m() >= want {
                break;
            }
            // A rider standing at the junction: it is decided now.
            let at = path.next_junction().map_or(path.end_m(), |(_, at)| at);
            let (changed, _) = path.extend_steps(at.max(rider_m), 0.0, 0.0, &mut |j| {
                first.take().unwrap_or(j.default)
            });
            if changed.is_none() {
                break;
            }
            any = true;
        }
        if any {
            path.rebuild_extended();
        }
        Some(path)
    }

    /// U-turn where the path ends at a road end: the last step is cut so
    /// the loop fits before the end (if the rider is not there yet), then
    /// the loop and the way back. Returns the first changed step index.
    fn turn_at_end(&mut self, rider_m: f64, reason: TurnReason) -> u64 {
        let n = self.steps.len();
        let last = &self.steps[n - 1];
        let mut first = self.next_index();
        let r = uturn_radius(match last.seg {
            Segment::Edge { edge, to_m, .. } => self.net.uturn_width(edge, to_m),
            _ => self.net.edge(last.edge).width_m,
        });
        let reach = uturn_reach(r) + 1.0;
        if let Segment::Edge { edge, from_m, to_m } = last.seg {
            let usable = (to_m - from_m).abs() - last.trim_start;
            let cut_at = last.end_m() - reach;
            if usable > reach + 2.0 && rider_m < cut_at - 1.0 {
                let to = if to_m > from_m {
                    to_m - reach
                } else {
                    to_m + reach
                };
                self.cut_last(edge, from_m, to);
                first = self.next_index() - 1;
            }
        }
        self.push_turnaround(reason);
        first
    }

    /// Replaces the last step's end (it must be an edge step).
    fn cut_last(&mut self, edge: usize, from_m: f64, to_m: f64) {
        let n = self.steps.len();
        let seg = Segment::Edge { edge, from_m, to_m };
        let old = &self.steps[n - 1];
        let mut step = make_step(&self.net, seg, None, None, old.entry_angle_deg, old.start_m);
        step.fillet = old.fillet.clone();
        step.fillet_len = old.fillet_len;
        step.trim_start = old.trim_start;
        // The same edge in the same direction: the route state is the same.
        step.route = old.route;
        step.plan_index = old.plan_index;
        step.rebuild(0.0);
        self.steps[n - 1] = step;
    }

    /// Where the path ends on the route's last part, in the field (a route
    /// that ends off the road, 2.7 Q1 (b)): appends a U-turn loop there,
    /// the part back to the road ([`RoutePlan::return_track`]) and the
    /// road on from where the part joined it, back the way the route came
    /// (a dead end's U-turn, so free ride goes on). Returns the first
    /// appended step's index; `None` elsewhere.
    fn return_from_field(&mut self) -> Option<u64> {
        let last = self.steps.last()?;
        let Segment::Track(i) = last.seg else {
            return None;
        };
        let plan = self.plan.clone()?;
        let back = plan.return_track()?;
        let part = self.track_part(i)?;
        if part.to.is_some() || back == i {
            return None;
        }
        let (edge, m) = part.from?;
        let len = self.net.geometry(edge).length();
        // The last edge step's direction: back against it, unless that is
        // no way at all (the part left right at the edge's start).
        let came_forward = plan.steps.iter().rev().find_map(|s| match *s {
            Segment::Edge {
                edge: e,
                from_m,
                to_m,
            } if e == edge => Some(to_m >= from_m),
            _ => None,
        })?;
        let mut to_m = if came_forward { 0.0 } else { len };
        if (to_m - m).abs() < 1.0 {
            to_m = len - to_m;
        }
        let first = self.next_index();
        self.push(Segment::Turnaround(TurnReason::DeadEnd)).ok()?;
        self.push(Segment::Track(back)).ok()?;
        self.push(Segment::Edge {
            edge,
            from_m: m,
            to_m,
        })
        .ok()?;
        Some(first)
    }

    /// Appends a U-turn loop and the way back along the last edge.
    fn push_turnaround(&mut self, reason: TurnReason) {
        let last = self.steps.last().expect("never empty");
        let Segment::Edge { edge, from_m, to_m } = last.seg else {
            return;
        };
        let len = self.net.geometry(edge).length();
        let back_to = if to_m >= from_m { 0.0 } else { len };
        self.push(Segment::Turnaround(reason)).expect("valid");
        self.push(Segment::Edge {
            edge,
            from_m: to_m,
            to_m: back_to,
        })
        .expect("valid edge");
    }

    /// Whether [`Self::extend_locking`] would change anything for a rider
    /// at `rider_m` with the same `lead_m` and `choose` – so a shared path
    /// is only copied when it changes. From [`lock_distance`] to the lock
    /// point of the exit chosen now nothing does: copied there in every
    /// step, the path was a new one in every frame before each junction,
    /// and all that is made from it was made again (spec 11.4.2 *Upload
    /// pacing*).
    pub fn needs_extend(
        &self,
        rider_m: f64,
        speed: f64,
        lead_m: f64,
        choose: &mut dyn FnMut(&Junction) -> usize,
    ) -> bool {
        if let Some(j) = self.known_junction() {
            let at = self.end_m();
            if rider_m + lead_m < at - lock_distance(speed) {
                return false;
            }
            let i = choose(j).min(j.exits.len() - 1);
            return rider_m + lead_m >= at - exit_lock_distance(speed, j.exits[i].angle_deg);
        }
        if let Some((j, at)) = self.next_junction() {
            if rider_m + lead_m < at - lock_distance(speed) {
                return false;
            }
            // The route goes on here without a decision (or turns round).
            if let Some(seg) = self.planned()
                && (matches!(seg, Segment::Edge { edge, .. } if !self.net.edge_cached(edge))
                    || matches!(self.planned_action(seg), Planned::Push | Planned::Turn))
            {
                return true;
            }
            let i = choose(&j).min(j.exits.len() - 1);
            return rider_m + lead_m >= at - exit_lock_distance(speed, j.exits[i].angle_deg);
        }
        (self.end_vertex().is_some() || self.planned().is_some() || self.ends_in_field())
            && self.end_m() - rider_m < HORIZON_M
    }

    /// Whether the path ends at a route's finish in the field (its last
    /// off-road part, 2.7 Q1 (b)): [`Self::extend`] turns there.
    fn ends_in_field(&self) -> bool {
        let Some(Segment::Track(i)) = self.steps.last().map(|s| s.seg) else {
            return false;
        };
        self.plan
            .as_ref()
            .and_then(|p| p.return_track())
            .is_some_and(|b| b != i && self.track_part(i).is_some_and(|p| p.to.is_none()))
    }

    /// What to do with the route's next step `seg` where the path ends.
    fn planned_action(&self, seg: Segment) -> Planned {
        let last = self.steps.last().expect("never empty").seg;
        // An off-road part starts where the edge step before it ends.
        if let Segment::Track(i) = seg {
            return match (last, self.track_part(i).and_then(|p| p.from)) {
                (Segment::Edge { edge, to_m, .. }, Some(f))
                    if f.0 == edge && (f.1 - to_m).abs() <= 0.5 =>
                {
                    Planned::Push
                }
                _ => Planned::Mismatch,
            };
        }
        let Segment::Edge { edge, from_m, to_m } = seg else {
            return Planned::Turn;
        };
        // The edge step after an off-road part starts where it ends.
        if let Segment::Track(i) = last {
            return match self.track_part(i).and_then(|p| p.to) {
                Some(t) if t.0 == edge && (t.1 - from_m).abs() <= 0.5 => Planned::Push,
                _ => Planned::Mismatch,
            };
        }
        let forward = to_m >= from_m;
        let (Some(v), Some(arrival)) = (self.end_vertex(), self.arrival()) else {
            return Planned::Mismatch;
        };
        if self.net.start_vertex(edge, forward) != v {
            return Planned::Mismatch;
        }
        let heading = self
            .net
            .arriving_direction(arrival.0, arrival.1, ARRIVAL_HEADING_M);
        let exits = self.net.exits(v, Some(arrival), heading);
        if exits.len() >= 2 && exits.iter().any(|e| e.edge == edge && e.forward == forward) {
            Planned::Junction
        } else {
            Planned::Push
        }
    }

    /// A U-turn of the route where the path ends: at a road end or
    /// junction like at a dead end (the last step is cut so the loop fits),
    /// part-way along an edge right there. Returns the first changed step.
    fn turn_here(&mut self, rider_m: f64) -> u64 {
        match (self.end_vertex(), self.arrival()) {
            (Some(v), Some(arrival)) => {
                let heading = self
                    .net
                    .arriving_direction(arrival.0, arrival.1, ARRIVAL_HEADING_M);
                let reason = if !self.net.exits(v, Some(arrival), heading).is_empty() {
                    TurnReason::Manual
                } else if self.net.at_built_edge(v) {
                    TurnReason::BuiltEdge
                } else if self.net.graph().boundary_vertices.contains(&v) {
                    TurnReason::Boundary
                } else {
                    TurnReason::DeadEnd
                };
                self.turn_at_end(rider_m, reason)
            }
            _ => {
                let first = self.next_index();
                self.push_turnaround(TurnReason::Manual);
                first
            }
        }
    }

    /// Back to the route after leaving it (spec §2.2.1 "leave route"): the
    /// path is kept up to the first vertex the rider can still turn at
    /// (beyond the lock point at `speed`), then the shortest way to a route
    /// point from where the rider left on (weighing route skipped against
    /// the detour) and that route step are appended. Returns the first
    /// changed step index.
    pub fn rejoin_route(&mut self, rider_m: f64, speed: f64) -> Result<u64, String> {
        let plan = self.plan.clone().ok_or("not riding a route")?;
        let (left_at, lap) = match self.route_state() {
            Some(RouteState::Off { left_at, lap }) => (left_at, lap),
            Some(RouteState::On { .. }) => return Err("already on the route".into()),
            _ => return Err("the route is finished".into()),
        };
        // Keep the path up to a vertex beyond the lock point.
        let keep_to = rider_m + lock_distance(speed);
        let mut k = self.step_index_at(keep_to);
        loop {
            let s = &self.steps[k];
            let at_vertex = match s.seg {
                Segment::Edge { edge, to_m, .. } => {
                    let len = self.net.geometry(edge).length();
                    to_m <= 0.0 || to_m >= len
                }
                Segment::Turnaround(_) | Segment::Track(_) => false,
            };
            if at_vertex || k + 1 == self.steps.len() {
                break;
            }
            k += 1;
        }
        let first_changed = self.first_index + k as u64 + 1;
        if k + 1 < self.steps.len() {
            self.steps.truncate(k + 1);
            self.steps[k].rebuild(0.0);
        }
        let (Some(v), Some((arr_edge, arr_fwd))) = (self.end_vertex(), self.arrival()) else {
            self.rebuild_route();
            return Err("no road to turn at ahead".into());
        };
        // Shortest ways from v (not straight back along the arrival).
        let (dist, came) = directed_dijkstra(&self.net, v, Some((arr_edge, !arr_fwd)), 30_000.0);
        let mut best: Option<(f64, usize)> = None;
        for i in left_at..plan.steps.len() {
            let Some(Segment::Edge { edge, from_m, to_m }) = plan.step(&self.net, i, lap) else {
                continue;
            };
            let forward = to_m >= from_m;
            let len = self.net.geometry(edge).length();
            let starts_at_vertex = if forward {
                from_m <= 0.5
            } else {
                from_m >= len - 0.5
            };
            if !starts_at_vertex {
                continue;
            }
            let u = self.net.start_vertex(edge, forward);
            let d = dist[u.0 as usize];
            if !d.is_finite() {
                continue;
            }
            // Not a U-turn into the route step.
            let last_edge = came[u.0 as usize].map_or((arr_edge, arr_fwd), |(e, f, _)| (e, f));
            if last_edge == (edge, !forward) {
                continue;
            }
            let skipped = plan.start_of(i) - plan.start_of(left_at);
            let score = d + 0.3 * skipped.max(0.0);
            if best.is_none_or(|(b, _)| score < b) {
                best = Some((score, i));
            }
        }
        let Some((_, i)) = best else {
            self.rebuild_route();
            return Err("no way back to the route found".into());
        };
        let target = self.ridden(i, lap).expect("checked");
        let Segment::Edge { edge, from_m, to_m } = target else {
            unreachable!("edge steps only");
        };
        let mut detour = Vec::new();
        let mut u = self.net.start_vertex(edge, to_m >= from_m);
        while let Some((e, f, prev)) = came[u.0 as usize] {
            detour.push(Segment::whole(&self.net, e, f));
            u = prev;
        }
        detour.reverse();
        detour.push(target);
        self.push_all(&detour)?;
        self.rebuild_route();
        Ok(first_changed)
    }

    /// Whether path distance `d` lies on a step of the route.
    pub fn on_route_at(&self, d: f64) -> bool {
        self.steps[self.step_index_at(d)].plan_index.is_some()
    }

    /// Whether [`Self::trim_behind`] would drop steps.
    pub fn needs_trim(&self, rider_m: f64) -> bool {
        self.steps.len() > 1 && self.steps[0].end_m() < rider_m - KEEP_BEHIND_M
    }

    /// Manual U-turn (spec §2.2.2) for a rider at `rider_m` riding at
    /// `speed`: the loop starts after the slow-down to U-turn speed; the
    /// path beyond is replaced by the way back. On a one-way road the loop
    /// moves ahead to the first stretch of the known path that may be
    /// ridden back (at most [`UTURN_ONEWAY_AHEAD_M`] further); without one
    /// the rider turns anyway and rides back against the one-way road.
    /// Returns the first changed step index, or `None` if no U-turn fits
    /// (in a loop already, or no room before the next corner).
    pub fn u_turn(&mut self, rider_m: f64, speed: f64) -> Option<u64> {
        if self.in_turnaround(rider_m) {
            return None;
        }
        let v0 = uturn_speed(uturn_radius(self.road_width_at(rider_m)));
        let brake = ((speed * speed - v0 * v0) / (2.0 * SLOW_DOWN_MPS2)).max(0.0);
        // Room to slow down and to steer to the centreline first.
        let at = rider_m + brake.max(UTURN_RUNUP_M);
        let first = self.step_index_at(at);
        // Where the loop fits: (step index, metres into its raw edge line).
        let fits = |k: usize| -> Option<f64> {
            let s = &self.steps[k];
            let next_trim = self.steps.get(k + 1).map_or(0.0, |n| n.trim_start);
            // Metres into the raw edge line (after the rounded corner).
            let into = at.max(s.start_m) - s.start_m;
            let raw_s = (into - s.fillet_len).max(1.0) + s.trim_start;
            (raw_s <= s.raw_len() - next_trim - 1.0).then_some(raw_s)
        };
        let mut window = Vec::new();
        for k in first..(first + 3).min(self.steps.len()) {
            if !matches!(self.steps[k].seg, Segment::Edge { .. }) {
                break; // turning already
            }
            window.push(k);
        }
        // Rather not back against a one-way road (or round a roundabout the
        // wrong way): the first stretch ahead within reach that may be
        // ridden back; only if there is none, here against the one-way road
        // (the rider then rides on against it to the first legal exit,
        // `RoadNetwork::exits`).
        let two_way = window
            .iter()
            .copied()
            .filter(|&k| {
                let s = &self.steps[k];
                s.start_m <= at + UTURN_ONEWAY_AHEAD_M
                    && self.net.edge(s.edge).oneway.allows(!s.forward())
            })
            .find_map(|k| Some((k, fits(k)?)));
        let (k, raw_s) = two_way.or_else(|| window.iter().find_map(|&k| Some((k, fits(k)?))))?;
        let Segment::Edge { edge, from_m, to_m } = self.steps[k].seg else {
            unreachable!("edge steps only");
        };
        let cut = if to_m >= from_m {
            from_m + raw_s
        } else {
            from_m - raw_s
        };
        self.steps.truncate(k + 1);
        self.cut_last(edge, from_m, cut);
        self.push_turnaround(TurnReason::Manual);
        self.rebuild_route();
        Some(self.first_index + k as u64)
    }

    /// Replaces the steps from `index` on with `segments` (a server
    /// correction or extension). `index` must lie after the first kept
    /// step and at most at [`Self::next_index`].
    pub fn replace_from(&mut self, index: u64, segments: &[Segment]) -> Result<(), String> {
        if index <= self.first_index || index > self.next_index() {
            return Err(format!(
                "step {index} outside the known path ({}..={})",
                self.first_index + 1,
                self.next_index()
            ));
        }
        let keep = (index - self.first_index) as usize;
        // Steps we already have stay (we may also know more than the server).
        let same = segments
            .iter()
            .zip(&self.steps[keep..])
            .take_while(|(a, b)| same_segment(a, &b.seg))
            .count();
        if same == segments.len() {
            return Ok(());
        }
        self.steps.truncate(keep + same);
        let n = self.steps.len();
        self.steps[n - 1].rebuild(0.0);
        self.push_all(&segments[same..])?;
        self.rebuild_route();
        Ok(())
    }

    /// Drops steps that ended more than [`KEEP_BEHIND_M`] behind `rider_m`.
    pub fn trim_behind(&mut self, rider_m: f64) {
        let mut drop = 0;
        while drop + 1 < self.steps.len() && self.steps[drop].end_m() < rider_m - KEEP_BEHIND_M {
            drop += 1;
        }
        if drop > 0 {
            self.steps.drain(..drop);
            self.first_index += drop as u64;
            self.rebuild_route();
        }
    }

    fn step_index_at(&self, d: f64) -> usize {
        debug_assert_eq!(self.starts.len(), self.steps.len());
        self.starts
            .partition_point(|start| *start <= d)
            .saturating_sub(1)
    }

    fn step_at(&self, d: f64) -> &Step {
        &self.steps[self.step_index_at(d)]
    }

    /// The edge under path distance `d`: (edge, forward, metres from the
    /// edge's `from` vertex); `None` in a U-turn loop.
    pub fn locate(&self, d: f64) -> Option<(usize, bool, f64)> {
        let s = self.step_at(d);
        let Segment::Edge { edge, from_m, .. } = s.seg else {
            return None;
        };
        let along = (d - s.start_m - s.fillet_len).max(0.0) + s.trim_start;
        let fwd = s.forward();
        Some((edge, fwd, if fwd { from_m + along } else { from_m - along }))
    }

    /// The path distance of a point on an edge (as from [`Self::locate`])
    /// ridden in the same direction, near path distance `near_m` (within
    /// 500 m); `None` if this path does not pass there.
    pub fn distance_of(&self, edge: usize, forward: bool, offset: f64, near_m: f64) -> Option<f64> {
        let from = self.by_edge.partition_point(|&(e, _)| e < edge);
        self.by_edge[from..]
            .iter()
            .take_while(|&&(e, _)| e == edge)
            .map(|&(_, i)| &self.steps[i])
            .filter(|s| s.is_near(near_m) && s.forward() == forward)
            .find_map(|s| s.distance_at(offset))
    }

    /// The edge steps [`Self::distance_of`] looks at near path distance
    /// `near_m`, in the path's order: for mapping many points at once (a
    /// point's distance is the first step's of its edge and direction that
    /// passes there).
    pub fn edge_steps_near(&self, near_m: f64) -> impl Iterator<Item = EdgeStep<'_>> {
        self.steps
            .iter()
            .filter(move |s| s.is_near(near_m))
            .filter_map(|s| match s.seg {
                Segment::Edge { edge, .. } => Some(EdgeStep {
                    edge,
                    forward: s.forward(),
                    step: s,
                }),
                _ => None,
            })
    }

    /// The "Road closed" barriers' gaps this path passes from `lo` to `hi`
    /// (path distances; spec 18D / 18L, [`crate::closure_gates`]), in the
    /// path's frame: each gate's distance and its gap right of the
    /// direction of travel.
    pub fn gates_between(&self, lo: f64, hi: f64) -> Vec<crate::closure_gates::PathGate> {
        if !self.net.has_closure_gates() {
            return Vec::new();
        }
        let gates = self.net.closure_gates();
        let mut out = Vec::new();
        let first = self.step_index_at(lo);
        for s in &self.steps[first..] {
            if s.start_m > hi {
                break;
            }
            let Segment::Edge { edge, from_m, to_m } = s.seg else {
                continue;
            };
            let fwd = to_m >= from_m;
            for g in gates.on_edge(edge) {
                let along = (g.along_m - from_m).abs();
                let within =
                    (g.along_m - from_m) * (to_m - from_m) >= 0.0 && along <= (to_m - from_m).abs();
                if !within {
                    continue;
                }
                let at = s.start_m + s.fillet_len + (along - s.trim_start);
                if at < lo || at > hi {
                    continue;
                }
                let gap = if fwd {
                    g.gap_fwd
                } else {
                    (-g.gap_fwd.1, -g.gap_fwd.0)
                };
                out.push(crate::closure_gates::PathGate { at, gap });
            }
        }
        out
    }

    /// The next U-turn loop starting after `d`: (path distance, reason).
    pub fn turnaround_ahead(&self, d: f64) -> Option<(f64, TurnReason)> {
        self.steps[self.step_index_at(d)..]
            .iter()
            .find_map(|s| match s.seg {
                Segment::Turnaround(r) if s.end_m() > d => Some((s.start_m, r)),
                _ => None,
            })
    }

    /// Distance to the end of the dead end the rider is riding into
    /// (spec §2.2.2: "Dead end in 800 m"), from the graph's dead-end flags.
    pub fn dead_end_ahead(&self, d: f64) -> Option<f64> {
        if let Some((
            at,
            TurnReason::DeadEnd
            | TurnReason::Boundary
            | TurnReason::Uncached
            | TurnReason::BuiltEdge,
        )) = self.turnaround_ahead(d)
        {
            return Some(at - d);
        }
        let (edge, forward, offset) = self.locate(d)?;
        let e = self.net.edge(edge);
        (forward && e.dead_end_m.is_some()).then(|| e.dead_end_m.unwrap_or(0.0) - offset)
    }

    /// Why there is a U-turn loop at `d`, if `d` lies in one.
    pub fn turnaround_at(&self, d: f64) -> Option<TurnReason> {
        match self.step_at(d).seg {
            Segment::Turnaround(r) if self.in_turnaround(d) => Some(r),
            _ => None,
        }
    }

    /// Whether `d` lies in a U-turn loop.
    pub fn in_turnaround(&self, d: f64) -> bool {
        let s = self.step_at(d);
        matches!(s.seg, Segment::Turnaround(_)) && d < s.end_m()
    }

    /// Where `d` lies in a U-turn (spec §2.6: the U-turn animation):
    /// `(progress, side)` with progress −1 … 0 over the run-up
    /// ([`UTURN_RUNUP_M`] before the loop) and 0 … 1 through the loop, and
    /// side +1 when the loop's main turn goes right (positive curvature,
    /// as a lean to the right), −1 left. `None` elsewhere.
    pub fn uturn_phase(&self, d: f64) -> Option<(f64, f64)> {
        let k = self.step_index_at(d);
        let step = self.steps[k..].iter().find(|s| {
            matches!(s.seg, Segment::Turnaround(_))
                && s.end_m() > d
                && s.start_m - d <= UTURN_RUNUP_M
        })?;
        let progress = if d < step.start_m {
            (d - step.start_m) / UTURN_RUNUP_M
        } else {
            (d - step.start_m) / step.len_m.max(1e-6)
        };
        // The bulb swings out a little first; its main turn is the long
        // middle arc.
        let side = if self.curvature(step.start_m + 0.5 * step.len_m) < 0.0 {
            -1.0
        } else {
            1.0
        };
        Some((progress.clamp(-1.0, 1.0), side))
    }
}

impl Track for RidePath {
    fn sample(&self, distance: f64) -> RoutePoint {
        self.route.sample(distance - self.begin_m())
    }

    fn turns_round(&self) -> bool {
        true
    }

    fn road_feel(&self) -> Option<&crate::road_feel::RoadFeelMap> {
        self.net.road_feel()
    }

    fn curvature(&self, distance: f64) -> f64 {
        self.route.curvature(distance - self.begin_m())
    }

    fn surface_at(&self, distance: f64) -> Surface {
        if let Some((part, along)) = self.off_road_at(distance) {
            return part.surface_at(along);
        }
        Surface::of_class(self.net.edge(self.step_at(distance).edge).class)
    }

    fn road_width_at(&self, distance: f64) -> f64 {
        if matches!(self.step_at(distance).seg, Segment::Track(_)) {
            return TRACK_WIDTH_M;
        }
        self.net.edge(self.step_at(distance).edge).width_m
    }

    fn road_span_at(&self, distance: f64) -> crate::track::RoadSpan {
        use crate::track::RoadSpan;
        match self.locate(distance) {
            None => RoadSpan::of_width(self.road_width_at(distance)),
            Some((edge, forward, s)) => {
                let r = self.net.edge_span(edge, s);
                if forward {
                    r
                } else {
                    RoadSpan {
                        left: r.right,
                        right: r.left,
                    }
                }
            }
        }
    }

    fn line_layout(&self, distance: f64) -> crate::riding_line::RoadLayout {
        let s = self.step_at(distance);
        let mut l = self.step_layout(s);
        if self.beside_a_wall(s) {
            let (span, half) = (self.road_span_at(distance), l.width_m / 2.0);
            l.cut_m = [half - span.left, half - span.right];
        }
        l
    }

    fn lines_at(&self, at: &[f64], out: &mut [f64]) {
        let Some(&first) = at.first() else { return };
        let mut k = self.step_index_at(first);
        for (&d, out) in at.iter().zip(out) {
            while self.starts.get(k + 1).is_some_and(|start| *start <= d) {
                k += 1;
            }
            *out = if self.beside_a_wall(&self.steps[k]) {
                self.line_layout(d).line()
            } else {
                self.steps[k].line_m
            };
        }
    }

    fn eased_line(&self, from: f64, to: f64) -> Option<f64> {
        let k = self.step_index_at(from);
        let here = &self.steps[k];
        let same = |i: usize| self.steps[i].line_m.to_bits() == here.line_m.to_bits();
        (k..self.steps.len())
            .take_while(|&i| i == k || self.starts[i] <= to)
            .all(|i| same(i) && !self.beside_a_wall(&self.steps[i]))
            .then_some(here.eased_m)
    }

    fn surface_height(&self, distance: f64, lateral: f64) -> f64 {
        let q = self.sample(distance).offset_position(lateral);
        // On an off-road part the wheels stand on the drawn terrain.
        if matches!(self.step_at(distance).seg, Segment::Track(_))
            && let Some(h) = self.net.ground().and_then(|g| g.height(q[0], q[2]))
        {
            return h;
        }
        let p = [q[0], q[2]];
        self.corner_height_at(distance, p)
            .or_else(|| self.junction_height_at(distance, p))
            .or_else(|| self.strips_height_at(distance, p))
            .unwrap_or(q[1])
    }

    fn sheltered(&self, distance: f64) -> bool {
        let s = self.step_at(distance);
        !matches!(s.seg, Segment::Track(_)) && self.net.edge(s.edge).tunnel
    }

    fn line_gate(&self, distance: f64) -> Option<crate::closure_gates::PathGate> {
        use crate::closure_gates::{EASE_IN_M, EASE_OUT_M, HOLD_AFTER_M, HOLD_BEFORE_M};
        self.gates_between(
            distance - HOLD_AFTER_M - EASE_OUT_M,
            distance + HOLD_BEFORE_M + EASE_IN_M,
        )
        .into_iter()
        .min_by(|a, b| (a.at - distance).abs().total_cmp(&(b.at - distance).abs()))
    }

    fn speed_limit(&self, distance: f64) -> Option<f64> {
        let k = self.step_index_at(distance);
        let mut limit: Option<f64> = None;
        for s in &self.steps[k..] {
            if s.start_m > distance + 250.0 {
                break;
            }
            let Some((v, span)) = s.slow else {
                continue;
            };
            let ahead = s.start_m - distance;
            if ahead < -span {
                continue; // passed
            }
            let allowed = (v * v + 2.0 * SLOW_DOWN_MPS2 * ahead.max(0.0)).sqrt();
            limit = Some(limit.map_or(allowed, |l: f64| l.min(allowed)));
        }
        limit
    }

    /// In a U-turn loop and on the run-up to it ([`UTURN_RUNUP_M`]): the
    /// rider is steered along the centreline, so the loop stays on the road.
    fn assisted(&self, distance: f64) -> bool {
        self.steps[self.step_index_at(distance)..]
            .iter()
            .take_while(|s| s.start_m - distance <= UTURN_RUNUP_M)
            .any(|s| matches!(s.seg, Segment::Turnaround(_)) && s.end_m() > distance)
    }

    fn extent(&self) -> Option<(f64, f64)> {
        Some((self.begin_m(), self.end_m()))
    }

    fn name_at(&self, distance: f64) -> String {
        if matches!(self.step_at(distance).seg, Segment::Track(_)) {
            return OFF_ROAD_NAME.to_owned();
        }
        let e = self.net.edge(self.step_at(distance).edge);
        e.name
            .clone()
            .unwrap_or_else(|| format!("{:?}", e.class).to_lowercase())
    }
}

/// What [`Track::name_at`] says on an off-road part of a route.
pub const OFF_ROAD_NAME: &str = "off-road";

/// What a route's next step means where the path ends.
enum Planned {
    /// Append it (the road just continues, or the route says so).
    Push,
    /// A U-turn.
    Turn,
    /// One of a junction's exits: chosen at the lock point.
    Junction,
    /// It does not start where the path ends.
    Mismatch,
}

/// Whether path step `seg` rides route step `planned`: the same edge in the
/// same direction (any part of it), or both U-turns.
fn rides(seg: &Segment, planned: &Segment) -> bool {
    match (seg, planned) {
        (
            Segment::Edge {
                edge: a,
                from_m: fa,
                to_m: ta,
            },
            Segment::Edge {
                edge: b,
                from_m: fb,
                to_m: tb,
            },
        ) => a == b && (ta >= fa) == (tb >= fb),
        (Segment::Turnaround(_), Segment::Turnaround(_)) => true,
        (Segment::Track(a), Segment::Track(b)) => a == b,
        _ => false,
    }
}

/// How a vertex was reached: (edge, forward, previous vertex).
pub type Reached = (usize, bool, VertexId);

/// Distances (m) from vertex `from` along rideable directions (one-way
/// roads respected) up to `max_m`, and how each vertex was reached: (edge,
/// forward, previous vertex). `forbid` is a first move not to take (back
/// along the arrival).
pub fn directed_dijkstra(
    net: &RoadNetwork,
    from: VertexId,
    forbid: Option<(usize, bool)>,
    max_m: f64,
) -> (Vec<f64>, Vec<Option<Reached>>) {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    let n = net.graph().vertices.len();
    let mut dist = vec![f64::INFINITY; n];
    let mut came: Vec<Option<Reached>> = vec![None; n];
    let mut heap = BinaryHeap::new();
    dist[from.0 as usize] = 0.0;
    // Costs as integer millimetres (a total order for the heap).
    heap.push(Reverse((0u64, from.0)));
    while let Some(Reverse((c, v))) = heap.pop() {
        let c = c as f64 / 1000.0;
        if c > dist[v as usize] + 1e-6 || c > max_m {
            continue;
        }
        let vid = VertexId(v);
        for &e in net.edges_at(vid) {
            let edge = net.edge(e);
            for forward in [true, false] {
                if net.start_vertex(e, forward) != vid || !edge.oneway.allows(forward) {
                    continue;
                }
                if vid == from && forbid == Some((e, forward)) {
                    continue;
                }
                let o = net.end_vertex(e, forward);
                let nc = c + net.geometry(e).length();
                if nc < dist[o.0 as usize] {
                    dist[o.0 as usize] = nc;
                    came[o.0 as usize] = Some((e, forward, vid));
                    heap.push(Reverse(((nc * 1000.0) as u64, o.0)));
                }
            }
        }
    }
    (dist, came)
}

fn same_segment(a: &Segment, b: &Segment) -> bool {
    match (a, b) {
        (
            Segment::Edge {
                edge: e1,
                from_m: f1,
                to_m: t1,
            },
            Segment::Edge {
                edge: e2,
                from_m: f2,
                to_m: t2,
            },
        ) => e1 == e2 && (f1 - f2).abs() < 0.02 && (t1 - t2).abs() < 0.02,
        (Segment::Turnaround(a), Segment::Turnaround(b)) => a == b,
        (Segment::Track(a), Segment::Track(b)) => a == b,
        _ => false,
    }
}

/// A step's raw geometry; `prev` gives the start of a turnaround, `part`
/// the line of an off-road part.
fn make_step(
    net: &RoadNetwork,
    seg: Segment,
    part: Option<&TrackPart>,
    prev: Option<&Step>,
    entry_angle_deg: f64,
    start_m: f64,
) -> Step {
    let (raw, edge) = match seg {
        Segment::Edge { edge, from_m, to_m } => (net.geometry(edge).slice(from_m, to_m), edge),
        Segment::Track(_) => {
            let p = part.expect("an off-road step has its part");
            (p.points.clone(), p.edge())
        }
        Segment::Turnaround(_) => {
            let p = prev.expect("a turnaround follows a step");
            (
                bulb(
                    *p.raw.last().expect("raw has points"),
                    p.raw_end_dir(),
                    uturn_radius(match p.seg {
                        Segment::Edge { edge, to_m, .. } => net.uturn_width(edge, to_m),
                        _ => net.edge(p.edge).width_m,
                    }),
                ),
                p.edge,
            )
        }
    };
    let raw_cum = cumulative(&raw);
    let mut step = Step {
        seg,
        edge,
        start_m,
        fillet: Vec::new(),
        fillet_len: 0.0,
        raw,
        raw_cum,
        trim_start: 0.0,
        points: Vec::new(),
        len_m: 0.0,
        entry_angle_deg,
        route: RouteState::Finished,
        plan_index: None,
        slow: None,
        line_m: 0.0,
        eased_m: 0.0,
    };
    if let Some(p) = prev
        && !matches!(seg, Segment::Turnaround(_))
        && !matches!(p.seg, Segment::Turnaround(_))
    {
        step.entry_angle_deg = signed_angle(p.raw_end_dir(), step.raw_start_dir()).to_degrees();
    }
    step
}

fn cumulative(pts: &[[f64; 3]]) -> Vec<f64> {
    let mut out = Vec::with_capacity(pts.len());
    let mut s = 0.0;
    for (i, p) in pts.iter().enumerate() {
        if i > 0 {
            s += ((p[0] - pts[i - 1][0]).powi(2) + (p[2] - pts[i - 1][2]).powi(2)).sqrt();
        }
        out.push(s);
    }
    out
}

fn polyline_len(pts: &[[f64; 3]]) -> f64 {
    *cumulative(pts).last().unwrap_or(&0.0)
}

fn point_at(pts: &[[f64; 3]], cum: &[f64], s: f64) -> [f64; 3] {
    let len = *cum.last().unwrap_or(&0.0);
    let s = s.clamp(0.0, len);
    if pts.len() < 2 {
        return pts[0];
    }
    let i = cum.partition_point(|&c| c <= s).clamp(1, pts.len() - 1);
    let seg = cum[i] - cum[i - 1];
    let t = if seg > 0.0 {
        (s - cum[i - 1]) / seg
    } else {
        0.0
    };
    std::array::from_fn(|k| pts[i - 1][k] + (pts[i][k] - pts[i - 1][k]) * t)
}

/// Points of `pts` from `a` to `b` metres (a ≤ b), ends included.
fn slice(pts: &[[f64; 3]], cum: &[f64], a: f64, b: f64) -> Vec<[f64; 3]> {
    let mut out = vec![point_at(pts, cum, a)];
    for (p, &c) in pts.iter().zip(cum) {
        if c > a + 1e-6 && c < b - 1e-6 {
            out.push(*p);
        }
    }
    if b > a + 1e-6 {
        out.push(point_at(pts, cum, b));
    }
    out
}

/// Quadratic Bézier from `p0` via control point `c` to `p2`, ~1 m apart.
fn bezier(p0: [f64; 3], c: [f64; 3], p2: [f64; 3]) -> Vec<[f64; 3]> {
    let span = ((p2[0] - p0[0]).powi(2) + (p2[2] - p0[2]).powi(2)).sqrt();
    let n = (span.ceil() as usize).clamp(4, 40);
    (0..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            let (a, b, d) = ((1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t), t * t);
            std::array::from_fn(|k| a * p0[k] + b * c[k] + d * p2[k])
        })
        .collect()
}

/// Rotates a horizontal direction by `a` rad (positive = right turn).
fn rotate(u: [f64; 2], a: f64) -> [f64; 2] {
    let (s, c) = a.sin_cos();
    [u[0] * c - u[1] * s, u[0] * s + u[1] * c]
}

/// The U-turn loop ("bulb") at `p` heading `dir`: 60° right, 300° left,
/// 60° right with radius `r`; it ends back at `p`, heading the other way.
fn bulb(p: [f64; 3], dir: [f64; 2], r: f64) -> Vec<[f64; 3]> {
    let mut pts = vec![p];
    let (mut pos, mut u) = ([p[0], p[2]], dir);
    let third = std::f64::consts::FRAC_PI_3;
    for (turn, sign) in [(third, 1.0), (5.0 * third, -1.0), (third, 1.0)] {
        let n = ((turn * r).ceil() as usize).max(2);
        let d = turn / n as f64 * sign;
        for _ in 0..n {
            let chord = 2.0 * r * (d.abs() / 2.0).sin();
            let m = rotate(u, d / 2.0);
            pos = [pos[0] + m[0] * chord, pos[1] + m[1] * chord];
            u = rotate(u, d);
            pts.push([pos[0], p[1], pos[1]]);
        }
    }
    // Close exactly (rounding).
    let last = pts.len() - 1;
    pts[last] = p;
    pts
}

fn placeholder_route() -> Route {
    placeholder_route_at([0.0; 3])
}

fn placeholder_route_at(p: [f64; 3]) -> Route {
    Route::from_points(
        "free-ride",
        "Free ride",
        vec![p, [p[0] + 1.0, p[1], p[2]]],
        false,
        5.0,
    )
    .expect("two distinct points")
}

#[cfg(test)]
mod tick_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{RoadGraph, VertexId};
    use crate::network::tests::{crossroads, graph};

    fn net(g: RoadGraph) -> Arc<RoadNetwork> {
        Arc::new(RoadNetwork::new(g))
    }

    /// A grid of 3 × 3 crossroads 200 m apart (vertices row by row,
    /// x = 200·col, z = 200·row), every neighbour connected.
    fn grid() -> RoadGraph {
        let mut v = Vec::new();
        for row in 0..3 {
            for col in 0..3 {
                v.push([f64::from(col) * 200.0, f64::from(row) * 200.0]);
            }
        }
        let mut e = Vec::new();
        for row in 0..3u32 {
            for col in 0..3u32 {
                let i = row * 3 + col;
                if col < 2 {
                    e.push((i, i + 1));
                }
                if row < 2 {
                    e.push((i, i + 3));
                }
            }
        }
        graph(&v, &e)
    }

    fn straight(_: &Junction) -> usize {
        usize::MAX
    }

    /// A tunnel edge shelters riders from the weather (spec §14 Phase 9,
    /// S6); other edges and fixed routes do not.
    #[test]
    fn tunnels_shelter_from_the_weather() {
        let mut g = crossroads();
        g.edges[0].tunnel = true;
        let n = net(g);
        let p = RidePath::start(n.clone(), 0, 50.0, false, 0.0, 0);
        assert!(p.sheltered(10.0));
        let q = RidePath::start(n, 1, 50.0, false, 0.0, 0);
        assert!(!q.sheltered(10.0));
        let route = crate::Route::from_points(
            "r",
            "R",
            vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]],
            false,
            5.0,
        )
        .unwrap();
        assert!(!route.sheltered(50.0));
    }

    #[test]
    fn path_follows_an_edge_and_stops_at_the_next_junction() {
        let n = net(crossroads());
        // Start 50 m west of the centre on edge 0 (centre → west), riding
        // east (backwards along the edge).
        let mut p = RidePath::start(n.clone(), 0, 50.0, false, 0.0, 0);
        assert_eq!(p.end_m(), 50.0);
        assert_eq!(p.end_vertex(), Some(VertexId(4)));
        let (j, at) = p.next_junction().unwrap();
        assert_eq!(at, 50.0);
        assert_eq!(j.exits.len(), 3);
        let s = p.sample(10.0);
        assert!((s.position[0] + 40.0).abs() < 1e-9);
        assert_eq!(s.direction, [1.0, 0.0]);
        // Before the lock point nothing is decided.
        assert_eq!(p.extend(37.0, &mut |_| panic!("not yet")), None);
        // At the lock point (12 m before) the choice is taken.
        let mut asked = 0;
        let changed = p.extend(38.0, &mut |j| {
            asked += 1;
            j.exits.iter().position(|e| e.edge == 3).unwrap() // right, south
        });
        assert_eq!(asked, 1);
        assert_eq!(changed, Some(1));
        // The exit, then (a dead end) the U-turn loop and the way back.
        assert_eq!(p.next_index(), 4);
        // The south arm ends: a dead end with a U-turn and the way back.
        assert!(p.end_m() > 50.0 + 2.0 * 200.0 - 40.0, "{}", p.end_m());
        let (at_turn, reason) = p.turnaround_ahead(30.0).unwrap();
        assert_eq!(reason, TurnReason::DeadEnd);
        assert!(at_turn > 200.0 && at_turn < 250.0, "{at_turn}");
        // The rider ends up heading north again after the loop.
        let back = p.sample(at_turn + 40.0);
        assert!(back.direction[1] < -0.99, "{back:?}");
    }

    /// Regression (free ride, Liechtenstein): through a sharp rounded
    /// corner on a climb the heights followed the Bézier parameter, so the
    /// whole climb of the cut-off 2 × 10 m was bunched into the apex (a
    /// ~33 % ramp at 120° on a 15 % road, far more at hairpins).
    #[test]
    fn rounded_corners_keep_the_road_gradient_through_hairpins() {
        // A hairpin (~177°) at vertex 1, climbing 10 % all the way.
        let mut g = graph(&[[0.0, 0.0], [100.0, 0.0], [0.0, 6.0]], &[(0, 1), (1, 2)]);
        let mut h0 = 0.0;
        for e in &mut g.edges {
            let len = e.length_m();
            let mut d: Vec<f64> = (0..)
                .map(|k| f64::from(k) * crate::graph::PROFILE_STEP_M)
                .take_while(|&d| d < len - 1e-9)
                .collect();
            d.push(len);
            e.profile = d.iter().map(|&d| h0 + 0.1 * d).collect();
            h0 += 0.1 * len;
        }
        let n = net(g);
        let segs = [
            Segment::Edge {
                edge: 0,
                from_m: 0.0,
                to_m: 100.0,
            },
            Segment::Edge {
                edge: 1,
                from_m: 0.0,
                to_m: n.geometry(1).length(),
            },
        ];
        let p = RidePath::from_segments(n, &segs, 0.0, 0).unwrap();
        let corner = p.step_start_m(1).unwrap();
        let (mut worst, mut d) = (0.0f64, corner - 30.0);
        let mut prev = p.sample(d).position[1];
        while d < corner + 40.0 {
            d += 0.25;
            let s = p.sample(d);
            worst = worst.max(s.grade.abs());
            // Continuous heights, never downhill.
            assert!(s.position[1] >= prev - 1e-9, "{d}: {s:?}");
            assert!(s.position[1] - prev < 0.25 * 0.3, "{d}: {s:?}");
            prev = s.position[1];
        }
        // The rider climbs the 2 m of the cut-off 20 m on the ~10 m curve,
        // spread over 20 m of road before and after it: 60 m of road on
        // ~50 m of path, ~12 % (the apex was > 100 %, the curve alone 19 %).
        assert!(worst > 0.1 && worst < 0.13, "{worst}");
        assert!((p.sample(corner - 25.0).grade - 0.1).abs() < 1e-6);
        assert!((p.sample(corner + 40.0).grade - 0.1).abs() < 1e-6);
    }

    /// A corner's line across the inside of a sharp turn, off the paved
    /// surface, has the height of the surface's rim: no step where it
    /// leaves the surface (user, 2026-12-21).
    #[test]
    fn beside_the_junction_the_ride_has_the_rims_height() {
        let paved = |p: [f64; 2]| (p[0] >= 1.0).then(|| 100.0 + 0.1 * p[0]);
        let c = [6.0, 0.0];
        let near = rim_height(paved, [0.99, 0.0], c).unwrap();
        assert!((near - 100.1).abs() < 1e-3, "{near}");
        let off = rim_height(paved, [-1.0, 0.0], c).unwrap();
        assert!((off - 100.1).abs() < 1e-3, "{off}");
        assert_eq!(rim_height(paved, [-9.0, 0.0], c), None);
        assert_eq!(rim_height(paved, c, c), None);
    }

    #[test]
    fn corners_are_rounded_and_continuous() {
        let n = net(crossroads());
        let mut p = RidePath::start(n, 0, 100.0, false, 0.0, 0);
        p.extend(89.0, &mut |j| {
            j.exits.iter().position(|e| e.edge == 2).unwrap() // left, north
        });
        // The path cuts the corner smoothly.
        let mut prev = p.sample(80.0);
        let mut max_turn: f64 = 0.0;
        let mut d = 80.0;
        while d < 125.0 {
            d += 0.25;
            let s = p.sample(d);
            let step = ((s.position[0] - prev.position[0]).powi(2)
                + (s.position[2] - prev.position[2]).powi(2))
            .sqrt();
            assert!(step < 0.3, "jump of {step} m at {d}");
            max_turn = max_turn.max(signed_angle(prev.direction, s.direction).abs());
            prev = s;
        }
        assert!(max_turn.to_degrees() < 6.0, "{}", max_turn.to_degrees());
        // The corner is never closer than ~2 m to the raw vertex.
        let closest = (0..200)
            .map(|i| {
                let s = p.sample(80.0 + f64::from(i) * 0.2).position;
                (s[0].powi(2) + s[2].powi(2)).sqrt()
            })
            .fold(f64::INFINITY, f64::min);
        assert!(closest > 1.5 && closest < 4.0, "{closest}");
        // Turning left: curvature negative in the corner.
        assert!(p.curvature(99.0) < 0.0);
        // A 90° corner (8 m radius) is taken at ~22 km/h.
        let v = p.speed_limit(95.0).unwrap();
        assert!(
            (v - (CORNER_LATERAL_MPS2 * 8.0f64).sqrt()).abs() < 0.3,
            "{v}"
        );
        assert!(p.speed_limit(60.0).unwrap() > v + 3.0);
    }

    #[test]
    fn plain_continuations_are_followed_up_to_the_horizon() {
        // A long line of 100 m edges without junctions.
        let v: Vec<[f64; 2]> = (0..40).map(|i| [f64::from(i) * 100.0, 0.0]).collect();
        let e: Vec<(u32, u32)> = (0..39).map(|i| (i, i + 1)).collect();
        let mut p = RidePath::start(net(graph(&v, &e)), 0, 0.0, true, 0.0, 0);
        assert!(p.needs_extend(0.0, 0.0, 0.0, &mut straight));
        assert_eq!(p.extend(0.0, &mut straight), Some(1));
        assert!(!p.needs_extend(0.0, 0.0, 0.0, &mut straight));
        assert!(p.end_m() >= HORIZON_M && p.end_m() < HORIZON_M + 100.1);
        assert!(p.next_junction().is_none());
        // Further along, more is added; old steps are dropped.
        p.extend(2500.0, &mut straight);
        assert!(p.needs_trim(2500.0));
        p.trim_behind(2500.0);
        assert!(!p.needs_trim(2500.0));
        assert!(p.begin_m() >= 2500.0 - KEEP_BEHIND_M - 100.0);
        assert!(p.first_index() > 10);
        let s = p.sample(2600.0);
        assert!((s.position[0] - 2600.0).abs() < 1e-6);
    }

    #[test]
    fn manual_u_turn_slows_turns_and_rides_back() {
        let v: Vec<[f64; 2]> = (0..4).map(|i| [f64::from(i) * 300.0, 0.0]).collect();
        let mut p = RidePath::start(
            net(graph(&v, &[(0, 1), (1, 2), (2, 3)])),
            1,
            0.0,
            true,
            0.0,
            0,
        );
        p.extend(0.0, &mut straight);
        let changed = p.u_turn(100.0, 10.0).unwrap();
        assert_eq!(changed, 0);
        let (at, reason) = p.turnaround_ahead(100.0).unwrap();
        assert_eq!(reason, TurnReason::Manual);
        // Braking from 36 km/h to ~10 km/h at 2 m/s² takes ~23 m.
        assert!((at - 123.0).abs() < 1.5, "{at}");
        // Speed limit: falls towards the loop, 10 km/h in it.
        let far = p.speed_limit(100.0).unwrap();
        assert!((far - 10.0).abs() < 0.2, "{far}");
        assert_eq!(
            p.speed_limit(at + 3.0),
            Some(uturn_speed(uturn_radius(5.0)))
        );
        // Steered on the run-up and in the loop.
        assert!(p.assisted(at + 3.0) && p.assisted(at - 3.0));
        assert!(!p.assisted(at - UTURN_RUNUP_M - 2.0));
        // After the loop: back west, on the other side of the centreline.
        let after = p.sample(at + 35.0);
        assert!(after.direction[0] < -0.99, "{after:?}");
        assert!((after.position[2]).abs() < 1e-6);
        // The way back goes through vertex 1 and on to the west end.
        p.extend(at + 40.0, &mut straight);
        let (t2, r2) = p.turnaround_ahead(at + 40.0).unwrap();
        assert_eq!(r2, TurnReason::DeadEnd);
        assert!(p.sample(t2).position[0] < 20.0);
        // No U-turn inside a loop.
        assert_eq!(p.u_turn(at + 2.0, 2.8), None);
    }

    /// The U-turn's phase for the animation (spec §2.6): the run-up from
    /// −1 to 0, the loop from 0 to 1, the side of its main turn.
    #[test]
    fn uturn_phase_runs_through_the_run_up_and_the_loop() {
        let v: Vec<[f64; 2]> = (0..4).map(|i| [f64::from(i) * 300.0, 0.0]).collect();
        let mut p = RidePath::start(
            net(graph(&v, &[(0, 1), (1, 2), (2, 3)])),
            1,
            0.0,
            true,
            0.0,
            0,
        );
        p.extend(0.0, &mut straight);
        p.u_turn(100.0, 10.0).unwrap();
        let (at, _) = p.turnaround_ahead(100.0).unwrap();
        assert_eq!(p.uturn_phase(at - UTURN_RUNUP_M - 1.0), None);
        let (half, side) = p.uturn_phase(at - 0.5 * UTURN_RUNUP_M).unwrap();
        assert!((half + 0.5).abs() < 1e-9);
        let mut last = -1.0;
        let mut turn = 0.0;
        let mut d = at;
        while let Some((q, s)) = p.uturn_phase(d) {
            assert!(q >= last && (0.0..=1.0).contains(&q), "{q}");
            assert_eq!(s, side);
            last = q;
            turn += p.curvature(d) * 0.1;
            d += 0.1;
        }
        assert!(last > 0.99, "{last}");
        // The side is the main turn's: the heading turns that way overall.
        assert_eq!(turn.signum(), side, "{turn}");
        assert_eq!(p.uturn_phase(d + 1.0), None);
    }

    /// Regression (pilot package: Fürst-Franz-Josef-Strasse in Vaduz, a
    /// one-way street, and roundabouts): a manual U-turn on a one-way road
    /// sent the rider back against it; at the next vertex there was no
    /// exit, so an automatic U-turn followed a few metres on and the rider
    /// turned back and forth in place. Now the loop goes on the first
    /// stretch ahead that may be ridden back, and without one the rider
    /// rides on against the one-way road to the first legal exit.
    #[test]
    fn manual_u_turn_on_a_one_way_road_turns_once() {
        // West → east: a one-way stretch 0 → 1 (edge 0, 60 m), then a
        // two-way road 1 → 2 (edge 1); a side road at 1 (edge 2) so the
        // way back has more than one exit.
        let v = [[0.0, 0.0], [60.0, 0.0], [400.0, 0.0], [60.0, 300.0]];
        let mut g = graph(&v, &[(0, 1), (1, 2), (1, 3)]);
        g.edges[0].oneway = crate::graph::Oneway::Forward;
        let n = net(g);
        let mut p = RidePath::start(n.clone(), 0, 5.0, true, 0.0, 0);
        // At the lock point of the junction at vertex 1: straight on east.
        p.extend(45.0, &mut |j| {
            j.exits.iter().position(|e| e.edge == 1).expect("east exit")
        });
        assert!(p.u_turn(10.0, 5.0).is_some());
        let (at, reason) = p.turnaround_ahead(10.0).unwrap();
        assert_eq!(reason, TurnReason::Manual);
        // Not on the one-way stretch: just after the junction (55 m on).
        assert!(at > 55.0 && at < 70.0, "{at}");
        // No step of the path runs against a one-way road.
        let against = |p: &RidePath| {
            p.segments_from(p.first_index()).iter().any(|s| match *s {
                Segment::Edge { edge, from_m, to_m } => !n.edge(edge).oneway.allows(to_m >= from_m),
                Segment::Turnaround(_) | Segment::Track(_) => false,
            })
        };
        assert!(!against(&p));
        // Riding on: back at vertex 1 the only way on is the side road (the
        // one-way stretch may not be ridden west) – no second U-turn.
        p.extend(at + 40.0, &mut |j| j.default);
        let (next, why) = p.turnaround_ahead(at + 40.0).unwrap();
        // The next turn is the side road's dead end, 300 m on.
        assert_eq!(why, TurnReason::DeadEnd, "{:?}", p.segments_from(0));
        assert!(next > at + 300.0, "{next} vs {at}");
        assert!(!against(&p));
        assert_eq!(
            p.locate(at + 60.0).map(|l| l.0),
            Some(2),
            "on the side road"
        );
        // Only one-way road ahead (a chain 0 → 1 → 2 of one-way edges, the
        // rider on the second): the U-turn goes back against it and at
        // vertex 1, with no legal exit, on against edge 0 – not a second
        // U-turn a few metres on.
        let v = [[-500.0, 0.0], [0.0, 0.0], [500.0, 0.0]];
        let mut g = graph(&v, &[(0, 1), (1, 2)]);
        g.edges[0].oneway = crate::graph::Oneway::Forward;
        g.edges[1].oneway = crate::graph::Oneway::Forward;
        let mut p = RidePath::start(net(g), 1, 100.0, true, 0.0, 0);
        p.extend(0.0, &mut straight);
        assert!(p.u_turn(10.0, 5.0).is_some());
        let (at, reason) = p.turnaround_ahead(10.0).unwrap();
        assert_eq!(reason, TurnReason::Manual);
        assert!(at < 40.0, "{at}");
        p.extend(at + 40.0, &mut straight);
        let (next, why) = p.turnaround_ahead(at + 40.0).unwrap();
        assert_eq!(why, TurnReason::DeadEnd);
        // At the west end: back 100 m along edge 1, then all of edge 0.
        assert!(next > at + 550.0, "{next} vs {at}");
    }

    #[test]
    fn u_turn_loop_closes_and_is_rideable() {
        let b = bulb([10.0, 5.0, 20.0], [1.0, 0.0], UTURN_RADIUS_M);
        assert_eq!(*b.last().unwrap(), [10.0, 5.0, 20.0]);
        let len = polyline_len(&b);
        assert!(
            (len - 7.0 * std::f64::consts::PI / 3.0 * UTURN_RADIUS_M).abs() < 0.3,
            "{len}"
        );
        // It stays within one radius of the road axis sideways.
        assert!(
            b.iter()
                .all(|p| (p[2] - 20.0).abs() <= UTURN_RADIUS_M + 1e-9)
        );
    }

    #[test]
    fn segments_round_trip_and_server_corrections() {
        let n = net(grid());
        // Start at the top-left corner heading east along the top row.
        let mut server = RidePath::start(n.clone(), 0, 0.0, true, 0.0, 0);
        let mut client = server.clone();
        // The server takes the default (straight) at vertex 1; the client
        // predicted a right turn.
        let right = |j: &Junction| {
            j.exits
                .iter()
                .position(|e| e.class == crate::network::TurnClass::Right)
                .unwrap()
        };
        assert_eq!(server.extend(189.0, &mut |j| j.default), Some(1));
        assert_eq!(client.extend(189.0, &mut |j| right(j)), Some(1));
        assert!((server.sample(300.0).position[2] - client.sample(300.0).position[2]).abs() > 50.0);
        // The correction: the server's steps from index 1.
        client.replace_from(1, &server.segments_from(1)).unwrap();
        for d in [150.0, 210.0, 300.0, 390.0] {
            assert_eq!(client.sample(d), server.sample(d));
        }
        // A path rebuilt from its segments is the same.
        let copy = RidePath::from_segments(n, &server.segments_from(0), 0.0, server.first_index())
            .unwrap();
        assert_eq!(copy.end_m(), server.end_m());
        assert_eq!(copy.sample(222.0), server.sample(222.0));
        // Same segments: nothing changes; out of range: refused.
        assert!(client.replace_from(1, &server.segments_from(1)).is_ok());
        assert!(client.replace_from(0, &[]).is_err());
        assert!(client.replace_from(9, &[]).is_err());
    }

    #[test]
    fn locate_and_map_positions_between_paths() {
        let n = net(grid());
        let mut a = RidePath::start(n.clone(), 0, 20.0, true, 0.0, 0);
        a.extend(0.0, &mut |j| j.default);
        let (edge, fwd, off) = a.locate(100.0).unwrap();
        assert_eq!((edge, fwd), (0, true));
        assert!((off - 120.0).abs() < 1e-9);
        // Another rider started earlier on the same edge: 100 m on our path
        // is 220 m on theirs... or the reverse mapping.
        let b = RidePath::start(n, 0, 0.0, true, 1000.0, 0);
        let d = b.distance_of(edge, fwd, off, 1100.0).unwrap();
        assert!((d - 1120.0).abs() < 1e-9, "{d}");
        assert_eq!(b.distance_of(edge, !fwd, off, 1100.0), None);
    }

    #[test]
    fn sharp_turns_slow_the_rider_down() {
        // From the west arm into a road doubling back at 150° to the north-west.
        let g = graph(
            &[[-200.0, 0.0], [0.0, 0.0], [-173.2, -100.0]],
            &[(0, 1), (1, 2), (1, 0)],
        );
        // Vertex 1 has edges 0 (west, in), 1 (sharp back-left) and 2 (a
        // parallel road back west): a junction.
        let mut p = RidePath::start(net(g), 0, 0.0, true, 0.0, 0);
        p.extend(189.0, &mut |j| {
            j.exits
                .iter()
                .position(|e| e.class == crate::network::TurnClass::SharpLeft)
                .unwrap()
        });
        let v = p.speed_limit(170.0).unwrap();
        assert!(v < 10.0 && v > SHARP_TURN_SPEED_MPS, "{v}");
        assert!((p.speed_limit(196.0).unwrap() - SHARP_TURN_SPEED_MPS).abs() < 1.0);
        // Further on only the dead end's U-turn is ahead.
        assert!(p.speed_limit(300.0).unwrap() > 10.0);
        // The lock point moves out with the speed.
        assert_eq!(lock_distance(3.0), LOCK_M);
        assert!((lock_distance(18.0) - LOCK_M - 76.6).abs() < 0.5);
    }

    /// Edge index of the grid edge from vertex `a` to `b` and its direction.
    fn grid_edge(n: &RoadNetwork, a: u32, b: u32) -> (usize, bool) {
        (0..n.graph().edges.len())
            .find_map(|i| {
                let e = n.edge(i);
                match (e.from.0, e.to.0) {
                    (f, t) if (f, t) == (a, b) => Some((i, true)),
                    (f, t) if (f, t) == (b, a) => Some((i, false)),
                    _ => None,
                }
            })
            .unwrap()
    }

    fn whole(n: &RoadNetwork, a: u32, b: u32) -> Segment {
        let (e, f) = grid_edge(n, a, b);
        Segment::whole(n, e, f)
    }

    /// On the grid: 20 m into 0→1, right (south) to 4, left (east) to 5,
    /// right to 8, then west towards 7, ending 100 m along.
    fn zigzag(n: &Arc<RoadNetwork>) -> Arc<RoutePlan> {
        let (e01, _) = grid_edge(n, 0, 1);
        let (e78, _) = grid_edge(n, 7, 8);
        let steps = vec![
            Segment::Edge {
                edge: e01,
                from_m: 20.0,
                to_m: 200.0,
            },
            whole(n, 1, 4),
            whole(n, 4, 5),
            whole(n, 5, 8),
            Segment::Edge {
                edge: e78,
                from_m: 200.0,
                to_m: 100.0,
            },
        ];
        Arc::new(RoutePlan::new(n, "zigzag", steps, false).unwrap())
    }

    /// Rides `p` from `from` to `to` m at standstill lock points, taking
    /// `choose`'s exits.
    fn ride(p: &mut RidePath, from: f64, to: f64, choose: &mut dyn FnMut(&Junction) -> usize) {
        let mut d = from;
        while d <= to {
            p.extend(d, choose);
            d += 5.0;
        }
    }

    /// Spec 4.7.4: offline, a free ride never leaves the tiles on the
    /// device – the exits beyond them are gone, the road ends in a U-turn
    /// "Uncached"; back online the exits come back.
    #[test]
    fn offline_a_free_ride_turns_at_the_edge_of_the_cached_area() {
        let n = net(grid());
        // Only row 0 of 100 m tiles from x 0 to 299: edge 0 – 1.
        n.set_cached_area(Some(crate::cached_area::CachedArea::new(
            100.0,
            [(0, 0), (1, 0), (2, 0)],
        )));
        let (e01, f01) = grid_edge(&n, 0, 1);
        let mut p = RidePath::start(n.clone(), e01, 50.0, f01, 0.0, 0);
        ride(&mut p, 0.0, 3000.0, &mut |j| j.default);
        for s in p.segments_from(0) {
            if let Segment::Edge { edge, .. } = s {
                assert_eq!(edge, e01, "never off the cached edge");
            }
        }
        let (at, why) = p.turnaround_ahead(0.0).unwrap();
        assert_eq!(why, TurnReason::Uncached);
        assert!(at < 200.0, "{at}");
        assert_eq!(p.dead_end_ahead(0.0), Some(at));
        // Online again: vertex 1 has its exits.
        n.set_cached_area(None);
        let heading = n.arriving_direction(e01, f01, 5.0);
        assert_eq!(n.exits(VertexId(1), Some((e01, f01)), heading).len(), 2);
        assert!(!n.exits_beyond_cache(VertexId(1), Some((e01, f01)), heading));
    }

    /// A route whose next step leaves the cached area turns there
    /// ("Uncached") and rides on only in it.
    #[test]
    fn offline_a_route_turns_where_its_next_step_leaves_the_cached_area() {
        let n = net(grid());
        let plan = zigzag(&n);
        n.set_cached_area(Some(crate::cached_area::CachedArea::new(
            100.0,
            [(0, 0), (1, 0), (2, 0)],
        )));
        // The HUD's "cached for … ahead": to where the route leaves the
        // cached tiles (the step 1 – 4 starts at 180 m), as the path turns.
        assert!((plan.cached_ahead_m(&n, 30.0, 100_000.0) - 150.0).abs() < 1e-6);
        assert_eq!(plan.cached_ahead_m(&n, 30.0, 100.0), 100.0);
        n.set_cached_area(None);
        assert!((plan.cached_ahead_m(&n, 30.0, 100_000.0) - (plan.length_m() - 30.0)).abs() < 1e-6);
        n.set_cached_area(Some(crate::cached_area::CachedArea::new(
            100.0,
            [(0, 0), (1, 0), (2, 0)],
        )));
        let mut p = RidePath::on_route(n.clone(), plan, 0.0, 0);
        ride(&mut p, 0.0, 3000.0, &mut |j| j.default);
        let (e01, _) = grid_edge(&n, 0, 1);
        for s in p.segments_from(0) {
            if let Segment::Edge { edge, .. } = s {
                assert_eq!(edge, e01, "never off the cached edge");
            }
        }
        assert_eq!(p.turnaround_ahead(0.0).unwrap().1, TurnReason::Uncached);
    }

    #[test]
    fn a_route_is_followed_and_shows_its_exit() {
        let n = net(grid());
        let plan = zigzag(&n);
        assert_eq!(plan.length_m(), 180.0 + 600.0 + 100.0);
        let mut p = RidePath::on_route(n.clone(), plan.clone(), 0.0, 0);
        assert_eq!(p.route_state(), Some(RouteState::On { next: 1, lap: 0 }));
        p.extend(0.0, &mut |j| j.default);
        // Vertex 1: the route's exit (south) is the default.
        let (j, at) = p.next_junction().unwrap();
        assert_eq!(at, 180.0);
        let south = j.route.unwrap();
        assert_eq!(j.default, south);
        assert_eq!(
            (j.exits[south].edge, j.exits[south].forward),
            grid_edge(&n, 1, 4)
        );
        ride(&mut p, 0.0, 1100.0, &mut |j| j.default);
        // All the way: south, east, south, west – then free ride.
        assert!(p.sample(300.0).direction[1] > 0.99, "south");
        assert!(p.sample(500.0).direction[0] > 0.99, "east");
        assert!(p.sample(820.0).direction[0] < -0.99, "west");
        let pr = p.route_progress(100.0).unwrap();
        assert!(pr.on_route && !pr.finished);
        assert!((pr.done_m - 100.0).abs() < 1e-6, "{pr:?}");
        // Rounded corners make the path a little shorter than the route.
        let pr = p.route_progress(500.0).unwrap();
        assert!((pr.done_m - 500.0).abs() < 10.0, "{pr:?}");
        assert_eq!(p.route_state(), Some(RouteState::Finished));
        assert!(p.route_progress(1050.0).unwrap().finished);
        assert!(!p.route_progress(1050.0).unwrap().on_route);
    }

    #[test]
    fn another_exit_leaves_the_route_and_rejoin_finds_it_again() {
        let n = net(grid());
        let plan = zigzag(&n);
        let mut p = RidePath::on_route(n.clone(), plan, 0.0, 0);
        // Straight on at vertex 1 (the route turns right).
        let straight = |j: &Junction| {
            j.exits
                .iter()
                .position(|e| e.class == crate::network::TurnClass::Straight)
                .unwrap()
        };
        p.extend(0.0, &mut |j| j.default);
        p.extend(169.0, &mut |j| straight(j));
        assert_eq!(
            p.route_state(),
            Some(RouteState::Off { left_at: 1, lap: 0 })
        );
        assert!(p.on_route_at(100.0) && !p.on_route_at(250.0));
        assert!(!p.route_progress(250.0).unwrap().on_route);
        // Off the route, junctions show no route exit (vertex 5 here).
        assert_eq!(p.next_junction().unwrap().0.route, None);
        // Back to the route: via 2 → 5, joining it where it goes 5 → 8.
        let changed = p.rejoin_route(170.0, 0.0).unwrap();
        assert_eq!(changed, 2);
        assert_eq!(p.route_state(), Some(RouteState::On { next: 4, lap: 0 }));
        assert!(!p.on_route_at(480.0), "the detour 2 → 5");
        assert!(p.on_route_at(650.0), "on 5 → 8");
        assert!(p.rejoin_route(170.0, 0.0).unwrap_err().contains("already"));
        // The same steps sent to a client give the same route state.
        let copy = RidePath::from_segments(n.clone(), &p.segments_from(0), 0.0, 0)
            .unwrap()
            .with_plan(p.plan().cloned());
        assert_eq!(copy.route_state(), p.route_state());
        // A path without a route cannot rejoin one.
        let mut free = RidePath::start(n, 0, 0.0, true, 0.0, 0);
        assert!(free.rejoin_route(0.0, 0.0).is_err());
        assert_eq!(free.route_state(), None);
    }

    #[test]
    fn route_u_turns_and_laps() {
        // Out and back on a line: 150 m along edge 1, turn, back to 0.
        let v: Vec<[f64; 2]> = (0..4).map(|i| [f64::from(i) * 300.0, 0.0]).collect();
        let n = net(graph(&v, &[(0, 1), (1, 2), (2, 3)]));
        let steps = vec![
            Segment::Edge {
                edge: 1,
                from_m: 0.0,
                to_m: 150.0,
            },
            Segment::Turnaround(TurnReason::Manual),
            Segment::Edge {
                edge: 1,
                from_m: 150.0,
                to_m: 0.0,
            },
            Segment::whole(&n, 0, false),
        ];
        let plan = Arc::new(RoutePlan::new(&n, "out-back", steps, false).unwrap());
        let mut p = RidePath::on_route(n.clone(), plan, 0.0, 0);
        p.extend(0.0, &mut straight);
        let (at, reason) = p.turnaround_ahead(0.0).unwrap();
        assert_eq!(reason, TurnReason::Manual);
        assert!((at - 150.0).abs() < 1e-6, "{at}");
        assert!(p.sample(at + 40.0).direction[0] < -0.99);
        assert_eq!(p.route_state(), Some(RouteState::Finished));
        // A loop round a block of the grid, ridden twice.
        let g = net(grid());
        let steps = vec![
            whole(&g, 0, 1),
            whole(&g, 1, 4),
            whole(&g, 4, 3),
            whole(&g, 3, 0),
        ];
        let plan = RoutePlan::new(&g, "block", steps, true).unwrap();
        assert!(plan.closes(&g));
        let mut p = RidePath::on_route(g.clone(), Arc::new(plan), 0.0, 0);
        ride(&mut p, 0.0, 1300.0, &mut |j| j.default);
        let pr = p.route_progress(900.0).unwrap();
        assert_eq!(pr.lap, 1, "{pr:?}");
        assert!(pr.on_route);
        assert!((pr.done_m - 100.0).abs() < 25.0, "{pr:?}");
        assert!(matches!(p.route_state(), Some(RouteState::On { .. })));
    }

    /// A path started anew where the rider was on a route (a turn
    /// round, a join from the terrain, spec 5.2.1) goes on from the route
    /// state before that place: the same step and lap, not the start.
    #[test]
    fn route_state_before_keeps_the_step_and_lap() {
        let g = net(grid());
        let steps = vec![
            whole(&g, 0, 1),
            whole(&g, 1, 4),
            whole(&g, 4, 3),
            whole(&g, 3, 0),
        ];
        let plan = Arc::new(RoutePlan::new(&g, "block", steps, true).unwrap());
        let mut p = RidePath::on_route(g.clone(), plan.clone(), 0.0, 0);
        ride(&mut p, 0.0, 1300.0, &mut |j| j.default);
        let d = 900.0;
        assert_eq!(p.route_progress(d).unwrap().lap, 1);
        let before = p.route_state_before(d).unwrap();
        assert!(
            matches!(before, RouteState::On { lap: 1, .. }),
            "{before:?}"
        );
        let (edge, forward, offset) = p.locate(d).unwrap();
        let joined = RidePath::start(g.clone(), edge, offset, forward, d, p.next_index())
            .with_plan_after(Some(plan.clone()), Some(before));
        let pr = joined.route_progress(d).unwrap();
        assert!(pr.on_route && pr.lap == 1, "{pr:?}");
        // Without it the lap would start over.
        let fresh = RidePath::start(g.clone(), edge, offset, forward, d, p.next_index())
            .with_plan(Some(plan));
        assert_eq!(fresh.route_progress(d).unwrap().lap, 0);
        // No route, no state.
        let free = RidePath::start(g, edge, offset, forward, d, 0);
        assert_eq!(free.route_state_before(d), None);
    }

    #[test]
    fn wild_discards_a_locked_exit_and_preserves_a_partly_ridden_lap() {
        let n = net(grid());
        let plan = Arc::new(
            RoutePlan::new(
                &n,
                "block",
                vec![
                    whole(&n, 0, 1),
                    whole(&n, 1, 4),
                    whole(&n, 4, 3),
                    whole(&n, 3, 0),
                ],
                true,
            )
            .unwrap(),
        );
        let mut p = RidePath::on_route(n.clone(), plan.clone(), 0.0, 0);
        ride(&mut p, 0.0, 1300.0, &mut |j| j.default);
        let d = 900.0;
        let old = p.route_progress(d).unwrap();
        assert_eq!(old.lap, 1);
        let seed = p.route_state_before(d).unwrap();
        let pos = p.locate(d);
        p.change_guidance(d, 9.0, None, None, RingRule::default());
        assert_eq!(p.locate(d), pos);
        assert!(p.plan().is_none() && p.route_progress(d).is_none());
        let (j, _) = p.next_junction().unwrap();
        assert!(j.route.is_none());
        // Staying on the same road, resume the same point on the same lap.
        p.change_guidance(d, 9.0, Some(plan.clone()), Some(seed), RingRule::default());
        assert_eq!(p.route_progress(d).unwrap(), old);
        // Recreate the reliable reset, whose retained trail contains lap 0.
        let reset = RidePath::from_segments(
            n,
            &p.segments_from(p.first_index()),
            p.begin_m(),
            p.first_index(),
        )
        .unwrap()
        .with_plan_at(plan, seed, d);
        assert_eq!(reset.route_progress(d).unwrap(), old);
        assert_eq!(reset.route_state(), p.route_state());
    }

    #[test]
    fn region_border_turns_the_rider_round() {
        let mut g = graph(&[[0.0, 0.0], [300.0, 0.0]], &[(0, 1)]);
        g.boundary_vertices.insert(VertexId(1));
        let mut p = RidePath::start(net(g), 0, 0.0, true, 0.0, 0);
        p.extend(0.0, &mut straight);
        let (_, reason) = p.turnaround_ahead(0.0).unwrap();
        assert_eq!(reason, TurnReason::Boundary);
        assert!(p.dead_end_ahead(0.0).unwrap() > 250.0);
    }

    /// A grid world's network (spec 4.7.5 E1: wire numbering by key), with
    /// `frontier` the vertices that are only a block's cut.
    fn grid_world(g: RoadGraph, frontier: &[u32]) -> Arc<RoadNetwork> {
        let mut n = crate::grid::part::WireNumbering::default();
        n.keyed = true;
        n.frontier.extend(frontier);
        Arc::new(RoadNetwork::new(g).with_wire_numbering(Some(Arc::new(n))))
    }

    /// Spec 4.7.5 W3 (a), E5: in a grid world a road that leaves what is
    /// built ends in a U-turn of kind 5, "End of the built world"; a
    /// block's cut whose next block is not loaded stays a border, and a
    /// package world's border stays "End of region".
    #[test]
    fn at_the_edge_of_the_built_world_the_rider_turns_round() {
        let mut g = graph(&[[0.0, 0.0], [300.0, 0.0]], &[(0, 1)]);
        g.boundary_vertices.insert(VertexId(1));
        let mut p = RidePath::start(grid_world(g.clone(), &[]), 0, 0.0, true, 0.0, 0);
        p.extend(0.0, &mut straight);
        let (at, reason) = p.turnaround_ahead(0.0).unwrap();
        assert_eq!(reason, TurnReason::BuiltEdge);
        assert_eq!(p.dead_end_ahead(0.0), Some(at));
        // Through the loop it says why.
        ride(&mut p, 0.0, at + 10.0, &mut straight);
        assert_eq!(p.turnaround_at(at + 5.0), Some(TurnReason::BuiltEdge));
        assert_eq!(p.turnaround_at(at - 5.0), None);
        // A block's cut (the frontier) is no edge of the built world.
        let mut p = RidePath::start(grid_world(g.clone(), &[1]), 0, 0.0, true, 0.0, 0);
        p.extend(0.0, &mut straight);
        assert_eq!(p.turnaround_ahead(0.0).unwrap().1, TurnReason::Boundary);
        // A package world (no wire numbering): "End of region".
        let mut p = RidePath::start(net(g), 0, 0.0, true, 0.0, 0);
        p.extend(0.0, &mut straight);
        assert_eq!(p.turnaround_ahead(0.0).unwrap().1, TurnReason::Boundary);
    }

    /// [`RidePath::needs_extend`] says yes exactly when extending changes
    /// the path: not from the earliest lock point on while the exit chosen
    /// locks later (spec 2.2.1 *Changeable until the last moment*).
    #[test]
    fn a_path_needs_extending_only_when_extending_changes_it() {
        let n = net(grid());
        let (e01, f01) = grid_edge(&n, 0, 1);
        let p = RidePath::start(n.clone(), e01, 0.0, f01, 0.0, 0);
        let (j, at) = p.next_junction().unwrap();
        let ahead = j.default;
        let turn = (0..j.exits.len())
            .find(|&i| j.exits[i].angle_deg.abs() > CORNER_DEG)
            .unwrap();
        assert!(j.exits[ahead].angle_deg.abs() <= CORNER_DEG);
        for (exit, lock) in [
            (ahead, exit_lock_distance(12.0, 0.0)),
            (turn, lock_distance(12.0)),
        ] {
            for lead in [0.0, 4.0] {
                let mut yes_from = None;
                for m in 0..at as i32 {
                    let d = f64::from(m);
                    let yes = p.needs_extend(d, 12.0, lead, &mut |_| exit);
                    let mut q = p.clone();
                    let (changed, _) = q.extend_locking(d, 12.0, lead, &mut |_| exit);
                    assert_eq!(yes, changed.is_some(), "exit {exit} at {d} m, lead {lead}");
                    if yes && yes_from.is_none() {
                        yes_from = Some(d);
                    }
                }
                let from = yes_from.unwrap();
                assert!((from - (at - lock - lead)).abs() <= 1.0, "{from}");
            }
        }
    }

    #[test]
    fn preview_extends_a_copy_through_the_junctions_ahead() {
        let n = net(grid());
        // Riding 0 → 1 (east) from 20 m along; the path ends at vertex 1.
        let (e01, f01) = grid_edge(&n, 0, 1);
        let p = RidePath::start(n.clone(), e01, 20.0, f01, 0.0, 0);
        let (j, at) = p.next_junction().unwrap();
        assert_eq!(at, 180.0);
        // Far enough already: nothing to preview.
        assert!(p.preview(0.0, 150.0, None).is_none());
        // 1 km ahead: through several junctions with the default exits.
        let ahead = p.preview(0.0, 1000.0, None).expect("extended");
        assert!(ahead.end_m() >= 1000.0, "{}", ahead.end_m());
        assert_eq!(ahead.extent(), Some((0.0, ahead.end_m())));
        // The original is unchanged (display only).
        assert_eq!((p.end_m(), p.next_index()), (180.0, 1));
        // The same geometry where both are known.
        assert_eq!(ahead.sample(100.0), p.sample(100.0));
        // Its geometry, made once at the end, is what extending junction by
        // junction makes.
        let mut step = p.clone();
        while step.end_m() < 1000.0 {
            let at = step.next_junction().map_or(step.end_m(), |(_, at)| at);
            step.extend(at, &mut |j| j.default).expect("extended");
        }
        assert_eq!(step.end_m(), ahead.end_m());
        for m in 0..ahead.end_m() as i32 {
            assert_eq!(ahead.sample(f64::from(m)), step.sample(f64::from(m)));
        }
        // The rider's choice at the next junction is taken there.
        let south = j
            .exits
            .iter()
            .position(|e| (e.edge, e.forward) == grid_edge(&n, 1, 4))
            .unwrap();
        let turned = p.preview(0.0, 1000.0, Some(south)).unwrap();
        assert_eq!(turned.segments_from(1)[0], whole(&n, 1, 4));
        let s = turned.sample(300.0);
        assert!(s.direction[1] > 0.99, "heading south: {s:?}");
    }
}
