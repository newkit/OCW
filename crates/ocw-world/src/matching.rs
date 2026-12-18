//! Map matching (spec §2.7, step 3): snaps a GPS track onto the road
//! graph with a hidden Markov model and the Viterbi algorithm (the
//! approach of Newson & Krumm, used by OSRM and Valhalla).
//!
//! - **States** are points on edges near a GPS point, with a riding
//!   direction: up to [`MatchParams::candidates`] edges within
//!   [`MatchParams::search_radius_m`], each in both directions – a one-way
//!   road against its direction too, but every metre ridden so counts
//!   [`MatchParams::oneway_factor`] times, so the legal way wins wherever
//!   the track allows it and a track that really rides against a one-way
//!   road (a library route, contraflow riding the map lacks) is kept as
//!   ridden instead of breaking.
//! - **Emission:** Gaussian in the distance to the road (σ =
//!   [`MatchParams::sigma_m`]).
//! - **Transition:** exponential in the difference between the distance
//!   along the roads and the straight distance between the two GPS points
//!   (β = [`MatchParams::beta_m`]); the road distance comes from a bounded
//!   Dijkstra over riding directions. A U-turn on an edge costs
//!   [`MatchParams::uturn_penalty_m`] extra, so it is only chosen where the
//!   track really turns back (out-and-back routes, spec §2.2.2).
//! - **Gaps and outliers:** points without a road nearby, or that no road
//!   connects to the previous point, are skipped and reported; a gap the
//!   graph cannot bridge within [`MatchParams::max_gap_m`] is an error.
//!
//! The result is the ordinary route format ([`RoutePlan`]) plus a report of
//! the stretches more than [`MatchParams::off_road_m`] from the matched
//! road (spec §2.7 step 5: problems are reported, not hidden).
//! [`match_gpx_report`] does it all from GPX text for a route planner:
//! the route's text, the matched share, the off-road parts as polylines.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use crate::geo::Projection;
use crate::gpx::Gpx;
use crate::graph::VertexId;
use crate::graph_route::{
    GraphRoute, OffRoadRule, RouteBreak, RoutePlan, RouteStep, TrackPoint, TrackStep,
};
use crate::network::RoadNetwork;
use crate::path::{Segment, TurnReason};

mod report;
pub mod roundtrip;
pub use report::{OffRoadPart, RouteMatch, match_gpx_report, match_gpx_report_with};

/// How many metres of road distance a metre against a one-way road
/// counts by default ([`MatchParams::oneway_factor`]).
pub const ONEWAY_FACTOR: f64 = 4.0;

/// A track whose points lie closer than this to the roads (median, m) is
/// the roads' own geometry, not GPS ([`MatchParams::exact_sigma_m`]).
pub const EXACT_TRACK_M: f64 = 0.05;
/// GPS noise (m) such a track is matched with by default.
pub const EXACT_SIGMA_M: f64 = 0.1;

/// Tuning of the matcher.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MatchParams {
    /// Roads further than this from a GPS point are no candidates (m).
    pub search_radius_m: f64,
    /// At most this many nearest edges per point.
    pub candidates: usize,
    /// GPS noise (m).
    pub sigma_m: f64,
    /// Tolerance of road distance vs straight distance (m).
    pub beta_m: f64,
    /// Extra cost of turning back on a road (m).
    pub uturn_penalty_m: f64,
    /// Points closer than this to the previous one are thinned out (m).
    pub resample_m: f64,
    /// Matched points further than this from their road are reported (m);
    /// a stretch of points all further than this from every road, of at
    /// least [`MatchParams::track_min_m`], becomes an off-road part (2.7
    /// Q3: the import dialog's "distance from roads").
    pub off_road_m: f64,
    /// Shortest such stretch (m of GPS track) that becomes an off-road
    /// part (2.7 Q3: the import dialog's "minimum stretch").
    pub track_min_m: f64,
    /// Largest stretch of skipped points before matching fails (m).
    pub max_gap_m: f64,
    /// Backwards jitter on one road that still counts as standing (m).
    pub backtrack_m: f64,
    /// Each metre against a one-way road counts this many metres of road
    /// distance (≥ 1; `f64::INFINITY`: never against a one-way road).
    pub oneway_factor: f64,
    /// GPS noise (m) for a track that lies on the roads – the median
    /// distance of its points to the nearest road under [`EXACT_TRACK_M`]:
    /// a route exported from the same graph (spec 2.7 *The route
    /// library*), a planner's line. Such a track is matched as it lies:
    /// with this noise, one-way roads as ridden (no
    /// [`MatchParams::oneway_factor`]) and every point where it turns back
    /// kept – it keeps the very edges it lies on, also a one-way
    /// carriageway or a roundabout ridden against its direction beside
    /// the legal way. 0: every track as GPS.
    pub exact_sigma_m: f64,
}

impl Default for MatchParams {
    fn default() -> Self {
        Self {
            search_radius_m: 50.0,
            candidates: 6,
            sigma_m: 10.0,
            beta_m: 25.0,
            uturn_penalty_m: 60.0,
            resample_m: 10.0,
            off_road_m: crate::graph_route::OFF_ROAD_AWAY_M,
            track_min_m: crate::graph_route::OFF_ROAD_MIN_M,
            max_gap_m: 1500.0,
            backtrack_m: 8.0,
            oneway_factor: ONEWAY_FACTOR,
            exact_sigma_m: EXACT_SIGMA_M,
        }
    }
}

impl MatchParams {
    /// The parameters with the off-road rule `rule` (2.7 Q3 (d)).
    pub fn with_rule(self, rule: OffRoadRule) -> Self {
        Self {
            off_road_m: rule.away_m,
            track_min_m: rule.min_m,
            ..self
        }
    }

    /// The off-road rule of these parameters.
    pub fn rule(&self) -> OffRoadRule {
        OffRoadRule {
            min_m: self.track_min_m,
            away_m: self.off_road_m,
        }
    }
}

/// A stretch of the GPS track away from the matched roads.
#[derive(Debug, Clone, PartialEq)]
pub struct OffRoad {
    /// First and last GPS point index (in the input).
    pub first: usize,
    pub last: usize,
    /// Largest distance to the matched road (m); infinite where no road was
    /// within the search radius.
    pub max_distance_m: f64,
}

/// Result of matching a track.
#[derive(Debug, Clone)]
pub struct MatchReport {
    pub plan: RoutePlan,
    /// Stretches more than [`MatchParams::off_road_m`] from the roads.
    pub off_road: Vec<OffRoad>,
    /// GPS points given, and used after thinning and skipping.
    pub points: usize,
    pub used: usize,
    /// U-turns in the route.
    pub uturns: usize,
    /// Length of the GPS track (m).
    pub gps_length_m: f64,
    /// Metres of the matched route against a one-way road's direction.
    pub against_oneway_m: f64,
}

impl MatchReport {
    /// Human-readable summary (for world-builder and the console).
    pub fn summary(&self) -> String {
        let mut s = format!(
            "{}: {:.2} km on the road graph ({} steps{}{}), GPS track {:.2} km, {} of {} points used",
            self.plan.name,
            self.plan.length_m() / 1000.0,
            self.plan.steps.len(),
            if self.uturns > 0 {
                format!(", {} U-turns", self.uturns)
            } else {
                String::new()
            },
            if self.plan.is_loop { ", a loop" } else { "" },
            self.gps_length_m / 1000.0,
            self.used,
            self.points
        );
        for o in &self.off_road {
            // A route's off-road start / end (2.7 Q1 (b)): listed below.
            if self.plan.starts_off_road() && o.first == 0
                || self.plan.ends_off_road() && o.last + 1 == self.points
            {
                continue;
            }
            if o.max_distance_m.is_finite() {
                s.push_str(&format!(
                    "\n  off the roads: points {}-{} (up to {:.0} m away)",
                    o.first, o.last, o.max_distance_m
                ));
            } else {
                s.push_str(&format!(
                    "\n  no road nearby: points {}-{}{}",
                    o.first,
                    o.last,
                    if self.plan.tracks.is_empty() {
                        " (skipped)"
                    } else {
                        ""
                    }
                ));
            }
        }
        // The off-road parts the route rides (spec 2.7).
        let last = self.plan.route_tracks().len();
        for (i, t) in self.plan.route_tracks().iter().enumerate() {
            let what = if i == 0 && self.plan.starts_off_road() {
                "off-road start"
            } else if i + 1 == last && self.plan.ends_off_road() {
                "off-road end"
            } else {
                "off-road part"
            };
            s.push_str(&format!(
                "\n  {what} {}: {:.0} m, ridden through the terrain{}",
                i + 1,
                t.length_m,
                match what {
                    "off-road start" =>
                        " (the ride starts on the terrain at the GPX's first point)",
                    "off-road end" => " (the finish is in the field at the GPX's last point)",
                    _ => "",
                }
            ));
            for (k, need) in &t.blocked {
                s.push_str(&format!(
                    "\n    a tree at ({:.1}, {:.1}) stands on the line: clearing it needs {:.1} m (more than {:.1} m), the GPX line is kept",
                    k.x,
                    k.z,
                    need,
                    crate::graph_route::TRUNK_BEND_MAX_M
                ));
            }
            if !t.bends.is_empty() {
                let most = t.bends.iter().map(|b| b.1).fold(0.0, f64::max);
                s.push_str(&format!(
                    "\n    moved round {} tree{} (up to {:.1} m)",
                    t.bends.len(),
                    if t.bends.len() == 1 { "" } else { "s" },
                    most
                ));
            }
        }
        if self.against_oneway_m >= 0.5 {
            s.push_str(&format!(
                "\n  against a one-way road: {:.0} m (ridden as the track rides it)",
                self.against_oneway_m
            ));
        }
        if !self.plan.off_road.is_default() {
            s.push_str(&format!("\n  {}", self.plan.off_road));
        }
        s
    }
}

/// Why a track could not be matched.
#[derive(Debug, Clone, PartialEq)]
pub enum MatchError {
    /// Fewer than two usable points.
    TooFewPoints,
    /// No point is near any road (another region?).
    NoRoadNearby,
    /// The roads do not connect the track around this point (input index).
    Broken { point: usize },
    /// Internal: the matched steps do not form a valid route.
    Invalid(RouteBreak),
    /// The GPX text does not parse ([`match_gpx_report`]).
    Gpx(String),
}

impl std::fmt::Display for MatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooFewPoints => write!(f, "the track needs at least two points"),
            Self::NoRoadNearby => write!(
                f,
                "no road of this world is near the track (another region?)"
            ),
            Self::Broken { point } => write!(
                f,
                "the roads of this world do not connect the track near point {point}"
            ),
            Self::Invalid(b) => write!(f, "matching produced an invalid route: {b}"),
            Self::Gpx(e) => write!(f, "not a GPX file: {e}"),
        }
    }
}

impl std::error::Error for MatchError {}

/// Matches a GPX file (projected with `proj`, the package's projection).
pub fn match_gpx(
    net: &RoadNetwork,
    gpx: &Gpx,
    proj: Projection,
    name: &str,
    params: &MatchParams,
) -> Result<MatchReport, MatchError> {
    let pts: Vec<[f64; 2]> = gpx
        .points
        .iter()
        .map(|p| proj.project(p.lat, p.lon))
        .collect();
    let ele: Vec<Option<f64>> = gpx.points.iter().map(|p| p.ele).collect();
    let mut r = match_with_tracks(net, &pts, &ele, name, params)?;
    r.gps_length_m = gpx.length_m();
    Ok(r)
}

/// Shortest stretch of a track away from the roads (m of GPS track,
/// along its own points) that becomes an off-road part of the route by
/// default ([`match_with_tracks`], [`MatchParams::track_min_m`]); shorter
/// ones are GPS noise and the matcher bridges them on the roads as before.
pub const TRACK_MIN_M: f64 = crate::graph_route::OFF_ROAD_MIN_M;
/// Shortest stretch near the roads between two off-road parts that is
/// matched onto them (m); shorter ones (a path crossing a road) stay in
/// the off-road part.
pub const ROAD_RUN_MIN_M: f64 = 80.0;
/// How far beyond [`MatchParams::off_road_m`] (m) an off-road stretch
/// beside a short road run must reach for the run to count as a crossing
/// (45 m with the default 30 m); GPS drifting 30 – 40 m beside a road
/// never does.
pub const CROSSING_FAR_M: f64 = 15.0;

/// Matches a track of local points (x, z) with their GPS heights onto
/// `net`, with **off-road parts** (spec 2.2.1, 4.4; M7): stretches of at
/// least [`MatchParams::track_min_m`] whose points are all further than
/// [`MatchParams::off_road_m`] from every road become track steps of the
/// route – a polyline from where the matched road part before them ends
/// to where the one after them starts – instead of a detour on the roads
/// or a break. The road parts between are matched as by [`match_track`].
/// Off-road stretches at the very start or end, of any length, start /
/// end the route off the road (2.7 Q1 (b)): the ride starts at the GPX's
/// first point on the terrain, the finish is at its last. The plan keeps
/// the rule ([`RoutePlan::off_road`]). Without such a stretch this is
/// [`match_track`].
pub fn match_with_tracks(
    net: &RoadNetwork,
    points: &[[f64; 2]],
    ele: &[Option<f64>],
    name: &str,
    params: &MatchParams,
) -> Result<MatchReport, MatchError> {
    let runs = off_road_runs(net, points, params);
    if !runs.iter().any(|r| r.off) {
        let mut r = match_track(net, points, name, params)?;
        r.plan.off_road = params.rule();
        return Ok(r);
    }
    // The road runs between the off-road ones.
    let on: Vec<&Run> = runs.iter().filter(|r| !r.off).collect();
    if on.is_empty() {
        return Err(MatchError::NoRoadNearby);
    }
    let mut steps: Vec<RouteStep> = Vec::new();
    let mut off_road: Vec<OffRoad> = Vec::new();
    let (mut used, mut uturns) = (0, 0);
    for (k, run) in on.iter().enumerate() {
        let sub = match_track(net, &points[run.a..=run.b], name, params).map_err(|e| match e {
            MatchError::Broken { point } => MatchError::Broken {
                point: point + run.a,
            },
            e => e,
        })?;
        used += sub.used;
        uturns += sub.uturns;
        off_road.extend(sub.off_road.iter().map(|o| OffRoad {
            first: o.first + run.a,
            last: o.last + run.a,
            max_distance_m: o.max_distance_m,
        }));
        let sub_steps = GraphRoute::from_plan(&sub.plan, net).steps;
        if k > 0 {
            // The off-road part from the previous road run to this one.
            let prev = on[k - 1];
            let (
                Some(RouteStep::Edge { id: fid, to_m, .. }),
                Some(RouteStep::Edge {
                    id: tid, from_m, ..
                }),
            ) = (steps.last(), sub_steps.first())
            else {
                return Err(MatchError::Invalid(RouteBreak::Track { step: steps.len() }));
            };
            let (first, last) = (prev.b + 1, run.a - 1);
            off_road.push(OffRoad {
                first,
                last,
                max_distance_m: runs
                    .iter()
                    .filter(|r| r.off && r.a >= first && r.b <= last)
                    .map(|r| r.max_m)
                    .fold(0.0, f64::max),
            });
            let t = TrackStep {
                points: (first..=last)
                    .map(|i| TrackPoint {
                        x: points[i][0],
                        z: points[i][1],
                        y: ele.get(i).copied().flatten(),
                        surface: None,
                    })
                    .collect(),
                from_edge: Some((*fid, *to_m)),
                to_edge: Some((*tid, *from_m)),
                trunks: Vec::new(),
            };
            steps.push(RouteStep::Track(t));
        }
        steps.extend(sub_steps);
    }
    // Off-road stretches before the first and after the last road run:
    // the route starts / ends off the road (2.7 Q1 (b)).
    let (a0, bn) = (on[0].a, on[on.len() - 1].b);
    let far = |first: usize, last: usize| {
        runs.iter()
            .filter(|r| r.off && r.a <= last && r.b >= first)
            .map(|r| r.max_m)
            .fold(0.0, f64::max)
    };
    let track_points = |first: usize, last: usize| -> Vec<TrackPoint> {
        (first..=last)
            .map(|i| TrackPoint {
                x: points[i][0],
                z: points[i][1],
                y: ele.get(i).copied().flatten(),
                surface: None,
            })
            .collect()
    };
    if a0 > 0 {
        off_road.push(OffRoad {
            first: 0,
            last: a0 - 1,
            max_distance_m: far(0, a0 - 1),
        });
        let Some(RouteStep::Edge { id, from_m, .. }) = steps.first() else {
            return Err(MatchError::Invalid(RouteBreak::Track { step: 0 }));
        };
        let t = TrackStep {
            points: track_points(0, a0 - 1),
            from_edge: None,
            to_edge: Some((*id, *from_m)),
            trunks: Vec::new(),
        };
        steps.insert(0, RouteStep::Track(t));
    }
    if bn + 1 < points.len() {
        let n = points.len() - 1;
        off_road.push(OffRoad {
            first: bn + 1,
            last: n,
            max_distance_m: far(bn + 1, n),
        });
        let Some(RouteStep::Edge { id, to_m, .. }) = steps.last() else {
            return Err(MatchError::Invalid(RouteBreak::Track { step: steps.len() }));
        };
        let t = TrackStep {
            points: track_points(bn + 1, n),
            from_edge: Some((*id, *to_m)),
            to_edge: None,
            trunks: Vec::new(),
        };
        steps.push(RouteStep::Track(t));
    }
    off_road.sort_by_key(|o| o.first);
    let route = GraphRoute {
        name: name.to_owned(),
        steps,
        is_loop: false,
        off_road: params.rule(),
    };
    let plan = route.resolve(net).map_err(MatchError::Invalid)?;
    let gps_length_m = points.windows(2).map(|w| dist2(w[0], w[1]).sqrt()).sum();
    Ok(MatchReport {
        against_oneway_m: against_oneway_m(net, &plan),
        plan,
        off_road,
        points: points.len(),
        used,
        uturns,
        gps_length_m,
    })
}

/// A stretch of consecutive track points, near the roads or away from
/// them (`off`).
#[derive(Debug, Clone, Copy)]
struct Run {
    a: usize,
    b: usize,
    off: bool,
    /// Largest distance to a road (m; infinite: none in the search radius).
    max_m: f64,
}

/// Splits a track into road runs and off-road runs of at least
/// [`MatchParams::track_min_m`] (shorter off-road stretches inside the
/// track stay in the road runs; at its start or end any length stays off
/// the road; road runs shorter than [`ROAD_RUN_MIN_M`] between two
/// off-road runs join them).
fn off_road_runs(net: &RoadNetwork, points: &[[f64; 2]], params: &MatchParams) -> Vec<Run> {
    let index = EdgeIndex::new(net, params.search_radius_m);
    let dist: Vec<f64> = points
        .iter()
        .map(|&p| {
            candidates(net, &index, p, params)
                .iter()
                .map(|s| s.dist)
                .fold(f64::INFINITY, f64::min)
        })
        .collect();
    let mut runs: Vec<Run> = Vec::new();
    for (i, &d) in dist.iter().enumerate() {
        let off = d > params.off_road_m;
        match runs.last_mut() {
            Some(r) if r.off == off => {
                r.b = i;
                r.max_m = r.max_m.max(d);
            }
            _ => runs.push(Run {
                a: i,
                b: i,
                off,
                max_m: d,
            }),
        }
    }
    // GPS length of a run along its own points (the legs to the
    // neighbouring runs' points do not count: a 40 m lay-by beside the
    // road stays short however far from the road it lies).
    let span = |r: &Run| -> f64 {
        points[r.a..=r.b]
            .windows(2)
            .map(|w| dist2(w[0], w[1]).sqrt())
            .sum()
    };
    let merge = |runs: Vec<Run>| -> Vec<Run> {
        let mut out: Vec<Run> = Vec::new();
        for r in runs {
            match out.last_mut() {
                Some(l) if l.off == r.off => {
                    l.b = r.b;
                    l.max_m = l.max_m.max(r.max_m);
                }
                _ => out.push(r),
            }
        }
        out
    };
    // Short road runs between two excursions of which one at least is
    // clear (a path crossing a road, a shortcut across the switchbacks it
    // cuts) join them first, one by one: a joined run is clear too.
    let clear = |r: &Run| r.max_m >= params.off_road_m + CROSSING_FAR_M;
    let mut runs = merge(runs);
    while let Some(k) = (1..runs.len().saturating_sub(1)).find(|&k| {
        !runs[k].off
            && runs[k - 1].off
            && runs[k + 1].off
            && (clear(&runs[k - 1]) || clear(&runs[k + 1]))
            && span(&runs[k]) < ROAD_RUN_MIN_M
    }) {
        runs[k].off = true;
        runs = merge(runs);
    }
    // Short off-road stretches inside the track are noise.
    for r in &mut runs {
        if r.off && r.a > 0 && r.b + 1 < points.len() && span(r) < params.track_min_m {
            r.off = false;
        }
    }
    let runs = merge(runs);
    // A road run needs two points to be matched.
    let mut runs: Vec<Run> = runs;
    for r in &mut runs {
        if !r.off && r.b == r.a {
            r.off = true;
        }
    }
    merge(runs)
}

/// How strictly a route of the repository (`routes/<world>/*.gpx`, spec
/// 2.7 *Routes come from GPX files*) must match a new build: the build
/// fails on a route that breaks one of these.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrictParams {
    /// Largest difference between the matched length and the GPX track's,
    /// as a share of the track (a detour or a short cut where a road is
    /// gone).
    pub max_length_share: f64,
    /// … but never less than this many metres (short routes).
    pub min_length_diff_m: f64,
    /// Stretches away from the roads ([`MatchReport::off_road`]) are
    /// allowed. Off by default: every point of a repository route lies on
    /// a road of the package. (Routes with off-road parts, the M7 branch's
    /// track steps, will turn this on for the parts they mark.)
    pub allow_off_road: bool,
}

impl Default for StrictParams {
    fn default() -> Self {
        Self {
            max_length_share: 0.05,
            min_length_diff_m: 200.0,
            allow_off_road: false,
        }
    }
}

/// One reason a route does not match a build, at a GPS point (input index)
/// where there is one.
#[derive(Debug, Clone, PartialEq)]
pub struct Mismatch {
    pub why: String,
    pub point: Option<usize>,
}

/// Matches `points` (local x, z; `gps_length_m` the track's own length) as
/// a route of the repository: like [`match_track`], but every problem the
/// report would list is an error (spec 2.7 *Routes come from GPX files*:
/// the build fails on a route that no longer matches, naming the place).
pub fn match_strict(
    net: &RoadNetwork,
    points: &[[f64; 2]],
    gps_length_m: f64,
    name: &str,
    params: &MatchParams,
    strict: &StrictParams,
) -> Result<MatchReport, Vec<Mismatch>> {
    let mut r = match match_track(net, points, name, params) {
        Ok(r) => r,
        Err(e) => {
            let point = match e {
                MatchError::Broken { point } => Some(point),
                _ => None,
            };
            return Err(vec![Mismatch {
                why: e.to_string(),
                point,
            }]);
        }
    };
    r.gps_length_m = gps_length_m;
    let mut out = Vec::new();
    if !strict.allow_off_road {
        for o in &r.off_road {
            out.push(Mismatch {
                why: if o.max_distance_m.is_finite() {
                    format!(
                        "points {}-{} are up to {:.0} m from the matched road",
                        o.first, o.last, o.max_distance_m
                    )
                } else {
                    format!("no road near points {}-{} (skipped)", o.first, o.last)
                },
                point: Some(o.first),
            });
        }
    }
    let diff = r.plan.length_m() - gps_length_m;
    if gps_length_m > 0.0
        && diff.abs()
            > strict
                .min_length_diff_m
                .max(strict.max_length_share * gps_length_m)
    {
        out.push(Mismatch {
            why: format!(
                "the matched route is {:.2} km, the GPX track {:.2} km ({:+.0} m: a road is gone or a detour was taken)",
                r.plan.length_m() / 1000.0,
                gps_length_m / 1000.0,
                diff
            ),
            point: None,
        });
    }
    if out.is_empty() { Ok(r) } else { Err(out) }
}

/// How a stored route came through a package rebuild (spec §4.4: "routes
/// are re-matched automatically and the world builder flags any that
/// break").
#[derive(Debug, Clone)]
pub enum CarriedOver {
    /// All its stable edge IDs are still there and join up.
    Kept(RoutePlan),
    /// It broke (`why`) and was re-matched from its old geometry.
    Rematched {
        why: RouteBreak,
        report: Box<MatchReport>,
    },
}

/// Carries `route` from the old package's graph (`old`, local metres of
/// projection `po`) over to a rebuilt one (`new`, projection `pn`; the
/// two may differ, e.g. a package rebuilt in UTM, spec 4.7.3 KP):
/// by stable edge ID if possible, otherwise by matching its old geometry.
/// Errors when neither works (the route must be redone).
pub fn carry_over(
    route: &crate::graph_route::GraphRoute,
    old: &RoadNetwork,
    po: Projection,
    new: &RoadNetwork,
    pn: Projection,
) -> Result<CarriedOver, String> {
    let why = match route.resolve(new) {
        Ok(plan) => return Ok(CarriedOver::Kept(plan)),
        Err(why) => why,
    };
    let old_plan = route
        .resolve(old)
        .map_err(|e| format!("{why}; and it does not fit the old graph either: {e}"))?;
    let pts: Vec<[f64; 2]> = old_plan
        .points(old, 10.0)
        .into_iter()
        .map(|p| {
            let (lat, lon) = po.unproject(p);
            pn.project(lat, lon)
        })
        .collect();
    let params = MatchParams {
        // The old geometry is exact, not GPS: tighter.
        sigma_m: 4.0,
        // The rule it was matched with (2.7 Q3 (d)).
        ..MatchParams::default().with_rule(route.off_road)
    };
    // Off-road parts stay off-road parts (spec 2.2.1): their heights come
    // back from the ground when the route is ridden.
    let ele = vec![None; pts.len()];
    let mut report = match_with_tracks(new, &pts, &ele, &route.name, &params)
        .map_err(|e| format!("{why}; re-matching failed: {e}"))?;
    if route.is_loop && report.plan.closes(new) && !report.plan.is_loop {
        let rule = report.plan.off_road;
        report.plan = RoutePlan::new(new, &route.name, report.plan.steps.clone(), true)
            .map_err(|e| e.to_string())?;
        report.plan.off_road = rule;
    }
    Ok(CarriedOver::Rematched {
        why,
        report: Box::new(report),
    })
}

/// Metres of `plan` against a one-way road's direction.
pub fn against_oneway_m(net: &RoadNetwork, plan: &RoutePlan) -> f64 {
    plan.steps
        .iter()
        .map(|s| match *s {
            Segment::Edge { edge, from_m, to_m }
                if !net.edge(edge).oneway.allows(to_m >= from_m) =>
            {
                (to_m - from_m).abs()
            }
            _ => 0.0,
        })
        .sum()
}

/// A state of the HMM: a point on an edge with a riding direction.
#[derive(Debug, Clone, Copy)]
struct State {
    edge: usize,
    s: f64,
    forward: bool,
    dist: f64,
    /// Against the edge's one-way direction.
    wrong: bool,
    /// On a road closed for bikes.
    closed: bool,
}

impl State {
    fn factor(&self, params: &MatchParams) -> f64 {
        factor(self.wrong, self.closed, params)
    }
}

/// How many metres of road distance a metre on a road closed for bikes
/// counts (spec 2.2.1, decision 2026-12-17: closed roads are never chosen
/// when another way exists): like a metre against a one-way road, so the
/// open way wins wherever the track allows it, and a track that really
/// rides a closed road is kept as ridden.
pub const CLOSED_FACTOR: f64 = ONEWAY_FACTOR;

/// How many metres of road distance a metre ridden counts (`wrong`:
/// against a one-way road; `closed`: on a road closed for bikes).
fn factor(wrong: bool, closed: bool, params: &MatchParams) -> f64 {
    let w = if wrong { params.oneway_factor } else { 1.0 };
    if closed { w * CLOSED_FACTOR } else { w }
}

/// Road distance of `m` metres ridden with `factor`.
fn ridden(m: f64, factor: f64) -> f64 {
    m * factor
}

/// How the route gets from one state to the next.
#[derive(Debug, Clone)]
enum Hop {
    /// Further along the same edge.
    Along,
    /// Back on the same edge, turning at `at` metres.
    UTurn { at: f64 },
    /// To the end of the edge, then these whole edges, then into the next.
    Via(Vec<(usize, bool)>),
}

struct Layer {
    /// Index of the GPS point (input).
    point: usize,
    states: Vec<State>,
    score: Vec<f64>,
    back: Vec<Option<(usize, Hop)>>,
}

/// Matches a track of local points (x, z) onto `net`.
pub fn match_track(
    net: &RoadNetwork,
    points: &[[f64; 2]],
    name: &str,
    params: &MatchParams,
) -> Result<MatchReport, MatchError> {
    let index = EdgeIndex::new(net, params.search_radius_m);
    // Thin out dense points.
    let kept = thin(points, params.resample_m, false);
    if kept.len() < 2 {
        return Err(MatchError::TooFewPoints);
    }
    // Candidates of every kept point.
    let mut near: Vec<Vec<State>> = kept
        .iter()
        .map(|&i| candidates(net, &index, points[i], params))
        .collect();
    // The roads' own geometry (a route exported from this graph, a
    // planner's line: the median point within EXACT_TRACK_M of a road) is
    // matched as it lies: tight noise, one-way roads as ridden, and every
    // point where it turns back kept (a U-turn's place).
    let exact = params.exact_sigma_m > 0.0 && {
        let mut d: Vec<f64> = near
            .iter()
            .filter_map(|c| c.iter().map(|s| s.dist).reduce(f64::min))
            .collect();
        d.sort_by(f64::total_cmp);
        d.get(d.len() / 2).is_some_and(|&m| m < EXACT_TRACK_M)
    };
    let tight;
    let (params, kept) = if exact {
        tight = MatchParams {
            sigma_m: params.exact_sigma_m.min(params.sigma_m),
            // As ridden (never against one, if so asked).
            oneway_factor: if params.oneway_factor.is_finite() {
                1.0
            } else {
                f64::INFINITY
            },
            ..*params
        };
        let kept = thin(points, params.resample_m, true);
        near = kept
            .iter()
            .map(|&i| candidates(net, &index, points[i], params))
            .collect();
        (&tight, kept)
    } else {
        (params, kept)
    };
    let sigma_m = params.sigma_m;
    let mut skipped: Vec<usize> = Vec::new();
    let mut layers: Vec<Layer> = Vec::new();
    // GPS track skipped since the last matched point (m, along the
    // points), and the first point of that gap.
    let mut gap_m = 0.0;
    let mut gap_from: Option<usize> = None;
    let mut before: Option<usize> = None;
    for (n, &i) in kept.iter().enumerate() {
        let step_m = before.map_or(0.0, |b| dist2(points[b], points[i]).sqrt());
        before = Some(i);
        let states = std::mem::take(&mut near[n]);
        if states.is_empty() {
            skipped.push(i);
            if !layers.is_empty() {
                gap_m += step_m;
                gap_from.get_or_insert(i);
                if gap_m > params.max_gap_m {
                    return Err(MatchError::Broken {
                        point: gap_from.unwrap_or(i),
                    });
                }
            }
            continue;
        }
        let emission = |s: &State| -0.5 * (s.dist / sigma_m).powi(2);
        let Some(prev) = layers.last() else {
            layers.push(Layer {
                point: i,
                score: states.iter().map(emission).collect(),
                back: vec![None; states.len()],
                states,
            });
            continue;
        };
        let gc = dist2(points[prev.point], points[i]).sqrt();
        let bound = gc * 3.0 + 300.0;
        let mut score = vec![f64::NEG_INFINITY; states.len()];
        let mut back: Vec<Option<(usize, Hop)>> = vec![None; states.len()];
        for (ai, a) in prev.states.iter().enumerate() {
            if !prev.score[ai].is_finite() {
                continue;
            }
            let reach = Reach::from(net, a, bound, params);
            for (bi, b) in states.iter().enumerate() {
                let Some((d, hop)) = hop(net, a, b, &reach, params) else {
                    continue;
                };
                let p = prev.score[ai] - (d - gc).abs() / params.beta_m + emission(b);
                if p > score[bi] {
                    score[bi] = p;
                    back[bi] = Some((ai, hop));
                }
            }
        }
        if score.iter().all(|s| !s.is_finite()) {
            // No road connects this point: an outlier, or a gap.
            skipped.push(i);
            gap_m += step_m;
            gap_from.get_or_insert(i);
            if gap_m > params.max_gap_m {
                return Err(MatchError::Broken {
                    point: gap_from.unwrap_or(i),
                });
            }
            continue;
        }
        gap_m = 0.0;
        gap_from = None;
        layers.push(Layer {
            point: i,
            states,
            score,
            back,
        });
    }
    if layers.is_empty() {
        return Err(MatchError::NoRoadNearby);
    }
    if layers.len() < 2 {
        return Err(MatchError::TooFewPoints);
    }
    // Backtrack the best sequence.
    let last = layers.last().expect("not empty");
    let mut si = (0..last.states.len())
        .max_by(|&a, &b| last.score[a].total_cmp(&last.score[b]))
        .expect("states");
    let mut chosen: Vec<(State, Option<Hop>)> = Vec::with_capacity(layers.len());
    for layer in layers.iter().rev() {
        let back = layer.back[si].clone();
        chosen.push((layer.states[si], back.as_ref().map(|b| b.1.clone())));
        if let Some((prev, _)) = back {
            si = prev;
        }
    }
    chosen.reverse();
    let mut steps = build_steps(net, &chosen);
    // A track that ends where it started: a loop, starting at the vertex.
    let mut is_loop = false;
    let (first_p, last_p) = (points[kept[0]], points[*kept.last().expect("kept")]);
    if dist2(first_p, last_p).sqrt() < 50.0 && steps.len() >= 3 {
        let (
            Segment::Edge {
                edge: e0,
                from_m: f0,
                to_m: t0,
            },
            Segment::Edge {
                edge: el,
                from_m: fl,
                to_m: tl,
            },
        ) = (steps[0], steps[steps.len() - 1])
        else {
            unreachable!("routes start and end on edges");
        };
        let len = net.geometry(e0).length();
        let fwd = t0 >= f0;
        let at_start = if fwd { fl <= 0.5 } else { fl >= len - 0.5 };
        if el == e0 && (tl >= fl) == fwd && at_start {
            steps.pop();
            steps[0] = Segment::Edge {
                edge: e0,
                from_m: if fwd { 0.0 } else { len },
                to_m: t0,
            };
            is_loop = true;
        }
    }
    let plan = RoutePlan::new(net, name, steps, false).map_err(MatchError::Invalid)?;
    let plan = if is_loop && plan.closes(net) {
        RoutePlan::new(net, name, plan.steps, true).map_err(MatchError::Invalid)?
    } else {
        plan
    };
    // Report: points far from their road, and skipped ones.
    let mut far: Vec<(usize, f64)> = chosen
        .iter()
        .zip(&layers)
        .filter(|(c, _)| c.0.dist > params.off_road_m)
        .map(|(c, l)| (l.point, c.0.dist))
        .collect();
    far.extend(skipped.iter().map(|&i| (i, f64::INFINITY)));
    far.sort_by_key(|f| f.0);
    let off_road = group_off_road(&far, &kept);
    let uturns = plan
        .steps
        .iter()
        .filter(|s| matches!(s, Segment::Turnaround(_)))
        .count();
    let gps_length_m = points.windows(2).map(|w| dist2(w[0], w[1]).sqrt()).sum();
    Ok(MatchReport {
        against_oneway_m: against_oneway_m(net, &plan),
        plan,
        off_road,
        points: points.len(),
        used: layers.len(),
        uturns,
        gps_length_m,
    })
}

/// The points kept of a track: none closer than `resample_m` to the one
/// before (`turns`: but every point where the track turns back), and the
/// last.
fn thin(points: &[[f64; 2]], resample_m: f64, turns: bool) -> Vec<usize> {
    let mut kept: Vec<usize> = Vec::new();
    for (i, p) in points.iter().enumerate() {
        match kept.last() {
            Some(&k)
                if dist2(points[k], *p).sqrt() < resample_m
                    && !(turns && turns_back(points, k, i)) => {}
            _ => kept.push(i),
        }
    }
    if let (Some(&last), true) = (kept.last(), points.len() > 1)
        && last != points.len() - 1
    {
        kept.push(points.len() - 1);
    }
    kept
}

/// The track turns back at point `i` (coming from point `k`): the next
/// point that is not on top of it lies behind (more than 90° off the way
/// it came).
fn turns_back(points: &[[f64; 2]], k: usize, i: usize) -> bool {
    let p = points[i];
    let came = [p[0] - points[k][0], p[1] - points[k][1]];
    if came[0].hypot(came[1]) < 0.01 {
        return false;
    }
    let Some(next) = points[i + 1..]
        .iter()
        .find(|q| dist2(**q, p).sqrt() >= 0.01)
    else {
        return false;
    };
    let goes = [next[0] - p[0], next[1] - p[1]];
    came[0] * goes[0] + came[1] * goes[1] < 0.0
}

/// Groups far / skipped points that follow each other (in `kept` order)
/// into stretches.
fn group_off_road(far: &[(usize, f64)], kept: &[usize]) -> Vec<OffRoad> {
    let pos: HashMap<usize, usize> = kept.iter().enumerate().map(|(k, &i)| (i, k)).collect();
    let mut out: Vec<OffRoad> = Vec::new();
    let mut last_k: Option<usize> = None;
    for &(i, d) in far {
        let k = pos[&i];
        match (out.last_mut(), last_k) {
            (Some(o), Some(lk)) if k == lk + 1 => {
                o.last = i;
                o.max_distance_m = o.max_distance_m.max(d);
            }
            _ => out.push(OffRoad {
                first: i,
                last: i,
                max_distance_m: d,
            }),
        }
        last_k = Some(k);
    }
    out
}

/// The route steps through the chosen states.
fn build_steps(net: &RoadNetwork, chosen: &[(State, Option<Hop>)]) -> Vec<Segment> {
    let mut pieces: Vec<Segment> = Vec::new();
    let first = chosen[0].0;
    let (mut edge, mut s, mut forward) = (first.edge, first.s, first.forward);
    let edge_piece = |edge: usize, from_m: f64, to_m: f64| Segment::Edge { edge, from_m, to_m };
    for (b, hop) in &chosen[1..] {
        let len = net.geometry(edge).length();
        match hop.as_ref().expect("every later state has a hop") {
            Hop::Along => {
                let to = if forward { s.max(b.s) } else { s.min(b.s) };
                pieces.push(edge_piece(edge, s, to));
                s = to;
            }
            Hop::UTurn { at } => {
                // Never behind where the route already got to.
                let at = if forward { s.max(*at) } else { s.min(*at) };
                let to = if forward { b.s.min(at) } else { b.s.max(at) };
                pieces.push(edge_piece(edge, s, at));
                pieces.push(Segment::Turnaround(TurnReason::Manual));
                pieces.push(edge_piece(edge, at, to));
                (s, forward) = (to, !forward);
            }
            Hop::Via(path) => {
                pieces.push(edge_piece(edge, s, if forward { len } else { 0.0 }));
                for &(e, f) in path {
                    pieces.push(Segment::whole(net, e, f));
                }
                let lb = net.geometry(b.edge).length();
                pieces.push(edge_piece(b.edge, if b.forward { 0.0 } else { lb }, b.s));
                (edge, s, forward) = (b.edge, b.s, b.forward);
            }
        }
    }
    merge(pieces)
}

/// Joins pieces along the same edge and drops empty ones (keeping each
/// U-turn between its two halves).
fn merge(pieces: Vec<Segment>) -> Vec<Segment> {
    const EMPTY_M: f64 = 0.05;
    let mut out: Vec<Segment> = Vec::new();
    for p in pieces {
        if let (
            Some(Segment::Edge {
                edge: pe,
                from_m: pf,
                to_m: pt,
            }),
            Segment::Edge { edge, from_m, to_m },
        ) = (out.last_mut(), p)
        {
            let (a, b) = (*pt - *pf, to_m - from_m);
            let same_way = a.abs() < EMPTY_M || b.abs() < EMPTY_M || (a > 0.0) == (b > 0.0);
            if *pe == edge && same_way && (from_m - *pt).abs() < 0.5 {
                *pt = to_m;
                continue;
            }
        }
        out.push(p);
    }
    out.retain(
        |s| !matches!(s, Segment::Edge { from_m, to_m, .. } if (to_m - from_m).abs() < EMPTY_M),
    );
    // A U-turn stays only between two pieces of its edge (rare otherwise: a
    // turn exactly at a vertex, where the next edge just starts there).
    let mut cleaned: Vec<Segment> = Vec::new();
    for (i, s) in out.iter().enumerate() {
        if let Segment::Turnaround(_) = s {
            let ok = matches!(
                (cleaned.last(), out.get(i + 1)),
                (Some(Segment::Edge { edge: a, .. }), Some(Segment::Edge { edge: b, .. })) if a == b
            );
            if !ok {
                continue;
            }
        }
        cleaned.push(*s);
    }
    cleaned
}

/// Road distance and hop from state `a` to `b`, if within reach.
fn hop(
    net: &RoadNetwork,
    a: &State,
    b: &State,
    reach: &Reach,
    params: &MatchParams,
) -> Option<(f64, Hop)> {
    let mut best: Option<(f64, Hop)> = None;
    let mut offer = |d: f64, h: Hop| {
        if best.as_ref().is_none_or(|(bd, _)| d < *bd) {
            best = Some((d, h));
        }
    };
    if a.edge == b.edge {
        let sign = if a.forward { 1.0 } else { -1.0 };
        if a.forward == b.forward {
            let progress = (b.s - a.s) * sign;
            if progress >= -params.backtrack_m {
                // Jitter backwards is allowed but not free (or a rider
                // could drift back along a road without turning).
                let d = if progress >= 0.0 {
                    ridden(progress, a.factor(params))
                } else {
                    -3.0 * progress
                };
                offer(d, Hop::Along);
            }
        } else {
            let at = if a.forward {
                a.s.max(b.s)
            } else {
                a.s.min(b.s)
            };
            offer(
                ridden((at - a.s).abs(), a.factor(params))
                    + ridden((at - b.s).abs(), b.factor(params))
                    + params.uturn_penalty_m,
                Hop::UTurn { at },
            );
        }
    }
    // Via the graph: off the end of a's edge, into b's edge at its start.
    let la = net.geometry(a.edge).length();
    let lb = net.geometry(b.edge).length();
    let ra = ridden(if a.forward { la - a.s } else { a.s }, a.factor(params));
    let rb = ridden(if b.forward { b.s } else { lb - b.s }, b.factor(params));
    let vb = net.start_vertex(b.edge, b.forward);
    if let Some((d, path)) = reach.path_to(vb) {
        // Not straight back along the edge just arrived on.
        let last = path.last().copied().unwrap_or((a.edge, a.forward));
        if last != (b.edge, !b.forward) {
            offer(ra + d + rb, Hop::Via(path));
        }
    }
    best
}

/// How a vertex was reached: (edge, forward, previous vertex).
type Came = (usize, bool, u32);

/// Bounded Dijkstra from the end of a state's edge (in its direction).
struct Reach {
    start: VertexId,
    dist: HashMap<u32, (f64, Option<Came>)>,
}

impl Reach {
    fn from(net: &RoadNetwork, a: &State, bound: f64, params: &MatchParams) -> Self {
        let start = net.end_vertex(a.edge, a.forward);
        let forbid = (a.edge, !a.forward);
        let mut dist: HashMap<u32, (f64, Option<Came>)> = HashMap::new();
        dist.insert(start.0, (0.0, None));
        let mut heap = BinaryHeap::new();
        heap.push(Reverse((0u64, start.0)));
        while let Some(Reverse((c, v))) = heap.pop() {
            let c = c as f64 / 1000.0;
            if c > bound || dist.get(&v).is_some_and(|d| c > d.0 + 1e-6) {
                continue;
            }
            let vid = VertexId(v);
            for &e in net.edges_at(vid) {
                let edge = net.edge(e);
                for forward in [true, false] {
                    if net.start_vertex(e, forward) != vid {
                        continue;
                    }
                    let wrong = !edge.oneway.allows(forward);
                    if wrong && !params.oneway_factor.is_finite() {
                        continue;
                    }
                    if v == start.0 && (e, forward) == forbid {
                        continue;
                    }
                    let o = net.end_vertex(e, forward).0;
                    let nc = c + ridden(
                        net.geometry(e).length(),
                        factor(wrong, edge.bike.is_closed(), params),
                    );
                    if nc <= bound && dist.get(&o).is_none_or(|d| nc < d.0) {
                        dist.insert(o, (nc, Some((e, forward, v))));
                        heap.push(Reverse(((nc * 1000.0) as u64, o)));
                    }
                }
            }
        }
        Self { start, dist }
    }

    /// Distance to `v` and the whole edges ridden there.
    fn path_to(&self, v: VertexId) -> Option<(f64, Vec<(usize, bool)>)> {
        let (d, _) = *self.dist.get(&v.0)?;
        let mut path = Vec::new();
        let mut u = v.0;
        while u != self.start.0 {
            let (_, came) = self.dist[&u];
            let Some((e, f, prev)) = came else { break };
            path.push((e, f));
            u = prev;
        }
        path.reverse();
        Some((d, path))
    }
}

/// Candidate states near `p`: the nearest point of each edge within the
/// search radius (the closest edges first), in each allowed direction.
fn candidates(
    net: &RoadNetwork,
    index: &EdgeIndex,
    p: [f64; 2],
    params: &MatchParams,
) -> Vec<State> {
    let mut best: HashMap<usize, (f64, f64)> = HashMap::new();
    for (edge, k) in index.near(p, params.search_radius_m) {
        let g = net.geometry(edge);
        let (a, b) = (g.points[k], g.points[k + 1]);
        let (a2, b2) = ([a[0], a[2]], [b[0], b[2]]);
        let ab = [b2[0] - a2[0], b2[1] - a2[1]];
        let len2 = ab[0] * ab[0] + ab[1] * ab[1];
        let t = if len2 > 0.0 {
            (((p[0] - a2[0]) * ab[0] + (p[1] - a2[1]) * ab[1]) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let c = [a2[0] + ab[0] * t, a2[1] + ab[1] * t];
        let d = dist2(c, p).sqrt();
        if d > params.search_radius_m {
            continue;
        }
        let s = g.cumulative[k] + (g.cumulative[k + 1] - g.cumulative[k]) * t;
        if best.get(&edge).is_none_or(|x| d < x.0) {
            best.insert(edge, (d, s));
        }
    }
    let mut near: Vec<(usize, f64, f64)> = best.into_iter().map(|(e, (d, s))| (e, d, s)).collect();
    near.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    near.truncate(params.candidates);
    let mut out = Vec::new();
    for (edge, dist, s) in near {
        for forward in [true, false] {
            let wrong = !net.edge(edge).oneway.allows(forward);
            if !wrong || params.oneway_factor.is_finite() {
                out.push(State {
                    edge,
                    s,
                    forward,
                    dist,
                    wrong,
                    closed: net.edge(edge).bike.is_closed(),
                });
            }
        }
    }
    out
}

/// Grid of edge geometry segments for the candidate search.
struct EdgeIndex {
    cell: f64,
    cells: HashMap<(i32, i32), Vec<(usize, usize)>>,
}

impl EdgeIndex {
    fn new(net: &RoadNetwork, cell: f64) -> Self {
        let cell = cell.max(10.0);
        let mut cells: HashMap<(i32, i32), Vec<(usize, usize)>> = HashMap::new();
        for e in 0..net.graph().edges.len() {
            let g = net.geometry(e);
            for (k, w) in g.points.windows(2).enumerate() {
                let (x0, x1) = (w[0][0].min(w[1][0]), w[0][0].max(w[1][0]));
                let (z0, z1) = (w[0][2].min(w[1][2]), w[0][2].max(w[1][2]));
                for cx in (x0 / cell).floor() as i32..=(x1 / cell).floor() as i32 {
                    for cz in (z0 / cell).floor() as i32..=(z1 / cell).floor() as i32 {
                        cells.entry((cx, cz)).or_default().push((e, k));
                    }
                }
            }
        }
        Self { cell, cells }
    }

    /// Segments in the cells within `r` of `p` (may contain duplicates).
    fn near(&self, p: [f64; 2], r: f64) -> impl Iterator<Item = (usize, usize)> + '_ {
        let (x0, x1) = (
            ((p[0] - r) / self.cell).floor() as i32,
            ((p[0] + r) / self.cell).floor() as i32,
        );
        let (z0, z1) = (
            ((p[1] - r) / self.cell).floor() as i32,
            ((p[1] + r) / self.cell).floor() as i32,
        );
        (x0..=x1)
            .flat_map(move |cx| (z0..=z1).map(move |cz| (cx, cz)))
            .filter_map(|c| self.cells.get(&c))
            .flatten()
            .copied()
    }
}

fn dist2(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{EdgeId, RoadGraph};
    use crate::network::tests::graph;

    /// A grid of 4 × 4 vertices 200 m apart (x = 200·col, z = 200·row).
    fn grid() -> RoadNetwork {
        let mut v = Vec::new();
        for row in 0..4 {
            for col in 0..4 {
                v.push([f64::from(col) * 200.0, f64::from(row) * 200.0]);
            }
        }
        let mut e = Vec::new();
        for row in 0..4u32 {
            for col in 0..4u32 {
                let i = row * 4 + col;
                if col < 3 {
                    e.push((i, i + 1));
                }
                if row < 3 {
                    e.push((i, i + 4));
                }
            }
        }
        RoadNetwork::new(graph(&v, &e))
    }

    /// Points every `step` m along a polyline, with deterministic noise of
    /// up to `noise` m sideways.
    fn sample(line: &[[f64; 2]], step: f64, noise: f64) -> Vec<[f64; 2]> {
        let mut out = Vec::new();
        let mut k = 0u64;
        for w in line.windows(2) {
            let len = dist2(w[0], w[1]).sqrt();
            let n = (len / step).ceil() as usize;
            for i in 0..n {
                let t = i as f64 / n as f64;
                k += 1;
                let r = crate::network::splitmix(k);
                let jx = ((r & 0xffff) as f64 / 65535.0 - 0.5) * 2.0 * noise;
                let jz = (((r >> 16) & 0xffff) as f64 / 65535.0 - 0.5) * 2.0 * noise;
                out.push([
                    w[0][0] + (w[1][0] - w[0][0]) * t + jx,
                    w[0][1] + (w[1][1] - w[0][1]) * t + jz,
                ]);
            }
        }
        out.push(*line.last().unwrap());
        out
    }

    /// Edge index between two vertices (either direction) and whether it
    /// runs from `a` to `b`.
    fn edge(net: &RoadNetwork, a: u32, b: u32) -> (usize, bool) {
        (0..net.graph().edges.len())
            .find_map(|i| {
                let e = net.edge(i);
                if e.from.0 == a && e.to.0 == b {
                    Some((i, true))
                } else if e.from.0 == b && e.to.0 == a {
                    Some((i, false))
                } else {
                    None
                }
            })
            .unwrap()
    }

    fn edges_of(plan: &RoutePlan) -> Vec<(usize, bool)> {
        plan.steps
            .iter()
            .filter_map(|s| match *s {
                Segment::Edge { edge, from_m, to_m } => Some((edge, to_m >= from_m)),
                Segment::Turnaround(_) | Segment::Track(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_noisy_track_matches_the_roads_it_rode() {
        let net = grid();
        // From 50 m east of vertex 0 east to vertex 2, south to 10, east to
        // 11 and 100 m on towards 15.
        let line = [
            [50.0, 0.0],
            [400.0, 0.0],
            [400.0, 400.0],
            [600.0, 400.0],
            [600.0, 500.0],
        ];
        let r = match_track(
            &net,
            &sample(&line, 8.0, 6.0),
            "zigzag",
            &MatchParams::default(),
        )
        .unwrap();
        let want = vec![
            edge(&net, 0, 1),
            edge(&net, 1, 2),
            edge(&net, 2, 6),
            edge(&net, 6, 10),
            edge(&net, 10, 11),
            edge(&net, 11, 15),
        ];
        assert_eq!(edges_of(&r.plan), want, "{}", r.summary());
        assert!(
            (r.plan.length_m() - 1050.0).abs() < 12.0,
            "{}",
            r.plan.length_m()
        );
        assert!(r.off_road.is_empty(), "{:?}", r.off_road);
        assert_eq!(r.uturns, 0);
        assert!(!r.plan.is_loop);
        // Starts 50 m along the first edge, ends ~100 m along the last.
        let Segment::Edge { from_m, .. } = r.plan.steps[0] else {
            panic!()
        };
        assert!((from_m - 50.0).abs() < 8.0, "{from_m}");
    }

    #[test]
    fn out_and_back_gets_a_u_turn() {
        let net = grid();
        // East along the top row to 300 m (mid-edge 1-2), back to 50 m.
        let line = [[0.0, 0.0], [300.0, 0.0], [50.0, 0.0]];
        let r = match_track(
            &net,
            &sample(&line, 8.0, 4.0),
            "out-back",
            &MatchParams::default(),
        )
        .unwrap();
        assert_eq!(r.uturns, 1, "{}", r.summary());
        let turn = r
            .plan
            .steps
            .iter()
            .position(|s| matches!(s, Segment::Turnaround(_)))
            .unwrap();
        let Segment::Edge { edge: e, to_m, .. } = r.plan.steps[turn - 1] else {
            panic!()
        };
        assert_eq!(e, edge(&net, 1, 2).0);
        assert!((to_m - 100.0).abs() < 10.0, "turns at ~300 m: {to_m}");
        assert!(
            (r.plan.length_m() - 550.0).abs() < 25.0,
            "{}",
            r.plan.length_m()
        );
    }

    #[test]
    fn a_loop_is_ridden_in_laps() {
        let net = grid();
        // Round the block 0-1-5-4 clockwise (x east, z south: east, south,
        // west, north), starting and ending 60 m east of vertex 0.
        let line = [
            [60.0, 0.0],
            [200.0, 0.0],
            [200.0, 200.0],
            [0.0, 200.0],
            [0.0, 0.0],
            [60.0, 0.0],
        ];
        let r = match_track(
            &net,
            &sample(&line, 8.0, 5.0),
            "block",
            &MatchParams::default(),
        )
        .unwrap();
        assert!(r.plan.is_loop, "{}", r.summary());
        assert!(r.plan.closes(&net));
        assert_eq!(edges_of(&r.plan).len(), 4);
        assert!(
            (r.plan.length_m() - 800.0).abs() < 1.0,
            "{}",
            r.plan.length_m()
        );
    }

    #[test]
    fn one_way_roads_are_matched_the_right_way_round() {
        // Two parallel roads 30 m apart: the northern one only westwards.
        let mut g: RoadGraph = graph(
            &[[0.0, 0.0], [400.0, 0.0], [0.0, -30.0], [400.0, -30.0]],
            &[(0, 1), (2, 3), (0, 2), (1, 3)],
        );
        g.edges[1].oneway = crate::graph::Oneway::Backward;
        let net = RoadNetwork::new(g);
        // Riding east right between them, slightly nearer the north road:
        // only the south road may be ridden eastwards.
        let line = [[20.0, -17.0], [380.0, -17.0]];
        let r = match_track(
            &net,
            &sample(&line, 10.0, 1.0),
            "oneway",
            &MatchParams::default(),
        )
        .unwrap();
        assert_eq!(edges_of(&r.plan), vec![(0, true)], "{}", r.summary());
    }

    /// Decision 2026-12-17 (spec 2.2.1): a track between a road closed
    /// for bikes and an open one is matched onto the open road; a track
    /// on a closed road with no other road near keeps it.
    #[test]
    fn closed_roads_lose_to_open_ones_but_a_track_on_one_keeps_it() {
        let mut g: RoadGraph = graph(
            &[[0.0, 0.0], [400.0, 0.0], [0.0, -30.0], [400.0, -30.0]],
            &[(0, 1), (2, 3), (0, 2), (1, 3)],
        );
        g.edges[1].bike = crate::graph::BikeAccess::NoBicycles;
        let net = RoadNetwork::new(g);
        // Slightly nearer the closed north road.
        let line = [[20.0, -17.0], [380.0, -17.0]];
        let r = match_track(
            &net,
            &sample(&line, 10.0, 1.0),
            "closed",
            &MatchParams::default(),
        )
        .unwrap();
        assert_eq!(edges_of(&r.plan), vec![(0, true)], "{}", r.summary());
        // Right on the closed road: kept.
        let mut lone: RoadGraph = graph(&[[0.0, 0.0], [400.0, 0.0]], &[(0, 1)]);
        lone.edges[0].bike = crate::graph::BikeAccess::Dismount;
        let net = RoadNetwork::new(lone);
        let r = match_track(
            &net,
            &sample(&[[20.0, 0.0], [380.0, 0.0]], 10.0, 1.0),
            "lone",
            &MatchParams::default(),
        )
        .unwrap();
        assert_eq!(edges_of(&r.plan), vec![(0, true)], "{}", r.summary());
    }

    /// A track that rides a one-way road against its direction, with no
    /// other road near, is kept as ridden (it broke before: "the roads do
    /// not connect the track"), and the report says so; never against it
    /// with `oneway_factor` infinite.
    #[test]
    fn a_track_against_a_one_way_road_is_kept_as_ridden() {
        let mut g: RoadGraph = graph(&[[0.0, 0.0], [400.0, 0.0], [800.0, 0.0]], &[(0, 1), (1, 2)]);
        g.edges[0].oneway = crate::graph::Oneway::Forward;
        let net = RoadNetwork::new(g);
        let pts = sample(&[[700.0, 0.0], [20.0, 0.0]], 10.0, 2.0);
        let r = match_track(&net, &pts, "contraflow", &MatchParams::default()).unwrap();
        assert_eq!(
            edges_of(&r.plan),
            vec![(1, false), (0, false)],
            "{}",
            r.summary()
        );
        assert!((r.against_oneway_m - 380.0).abs() < 15.0, "{}", r.summary());
        assert!(
            r.summary().contains("against a one-way road"),
            "{}",
            r.summary()
        );
        let never = MatchParams {
            oneway_factor: f64::INFINITY,
            ..MatchParams::default()
        };
        // Never against it: the stretch is skipped (or the track breaks).
        if let Ok(r) = match_track(&net, &pts, "contraflow", &never) {
            assert!(r.against_oneway_m < 0.5, "{}", r.summary());
            assert!(!r.off_road.is_empty(), "{}", r.summary());
        }
    }

    /// A stretch of skipped points counts its own length once: 300 m with
    /// no road within 50 m is a gap of 300 m, not the sum of every
    /// skipped point's distance back to the last matched one (which broke
    /// the match after about 170 m).
    #[test]
    fn a_gap_counts_its_own_length() {
        let net = RoadNetwork::new(graph(&[[0.0, 0.0], [1000.0, 0.0]], &[(0, 1)]));
        let line = [
            [0.0, 0.0],
            [300.0, 0.0],
            [300.0, -80.0],
            [600.0, -80.0],
            [600.0, 0.0],
            [1000.0, 0.0],
        ];
        let r = match_track(
            &net,
            &sample(&line, 10.0, 0.0),
            "gap",
            &MatchParams::default(),
        )
        .unwrap();
        assert!(
            r.off_road.iter().any(|o| o.max_distance_m.is_infinite()),
            "{}",
            r.summary()
        );
        // A gap longer than `max_gap_m` still breaks, at its first point.
        let short = MatchParams {
            max_gap_m: 200.0,
            ..MatchParams::default()
        };
        let pts = sample(&line, 10.0, 0.0);
        let first_far = pts.iter().position(|p| p[1] < -50.0).unwrap();
        assert_eq!(
            match_track(&net, &pts, "gap", &short).unwrap_err(),
            MatchError::Broken { point: first_far }
        );
    }

    /// The point where a track turns back survives the thinning: the
    /// U-turn stays where it was, also with points closer than
    /// `resample_m`.
    #[test]
    fn a_u_turn_stays_where_the_track_turned() {
        let net = RoadNetwork::new(graph(&[[0.0, 0.0], [1000.0, 0.0]], &[(0, 1)]));
        let line = [[100.0, 0.0], [523.81, 0.0], [250.0, 0.0]];
        let r = match_track(
            &net,
            &sample(&line, 7.0, 0.0),
            "back",
            &MatchParams::default(),
        )
        .unwrap();
        let turn = r
            .plan
            .steps
            .iter()
            .position(|s| matches!(s, Segment::Turnaround(_)))
            .expect("a U-turn");
        let Segment::Edge { to_m, .. } = r.plan.steps[turn - 1] else {
            panic!("an edge before the U-turn");
        };
        assert!((to_m - 523.81).abs() < 0.01, "{to_m}: {}", r.summary());
    }

    #[test]
    fn gaps_and_off_road_stretches_are_reported() {
        let net = grid();
        // Along the top row; a stretch 40 m north of the road (a parallel
        // path missing in the package), and an outlier 300 m off.
        let mut pts = sample(&[[0.0, 0.0], [600.0, 0.0]], 10.0, 0.0);
        for p in pts.iter_mut().skip(20).take(6) {
            p[1] = -40.0;
        }
        pts[40] = [300.0, -300.0];
        let r = match_track(&net, &pts, "gappy", &MatchParams::default()).unwrap();
        assert_eq!(edges_of(&r.plan).len(), 3, "{}", r.summary());
        assert!(
            r.off_road
                .iter()
                .any(|o| o.first == 20 && o.last == 25 && o.max_distance_m > 35.0),
            "{:?}",
            r.off_road
        );
        assert!(
            r.off_road
                .iter()
                .any(|o| o.first == 40 && !o.max_distance_m.is_finite()),
            "{:?}",
            r.off_road
        );
        assert!(r.summary().contains("no road nearby: points 40-40"));
        // Far from every road: no route.
        let far = sample(&[[5000.0, 5000.0], [5600.0, 5000.0]], 10.0, 0.0);
        assert_eq!(
            match_track(&net, &far, "x", &MatchParams::default()).unwrap_err(),
            MatchError::NoRoadNearby
        );
        assert_eq!(
            match_track(&net, &[[0.0, 0.0]], "x", &MatchParams::default()).unwrap_err(),
            MatchError::TooFewPoints
        );
    }

    #[test]
    fn a_shortcut_through_a_block_becomes_an_off_road_part() {
        let net = grid();
        // Along the top row to 200 m, diagonally through the block to the
        // second row at x = 400, along it to 600 m.
        let line = [[0.0, 0.0], [200.0, 0.0], [400.0, 200.0], [600.0, 200.0]];
        let pts = sample(&line, 10.0, 2.0);
        let ele: Vec<Option<f64>> = (0..pts.len()).map(|i| Some(400.0 + i as f64)).collect();
        let r = match_with_tracks(&net, &pts, &ele, "shortcut", &MatchParams::default()).unwrap();
        assert_eq!(r.plan.tracks.len(), 1, "{}", r.summary());
        let k = r
            .plan
            .steps
            .iter()
            .position(|s| matches!(s, Segment::Track(0)))
            .expect("a track step");
        assert!(k > 0 && k + 1 < r.plan.steps.len());
        let part = r.plan.track(0).unwrap();
        // It cuts through the block (not round it on the roads).
        assert!(
            part.points
                .iter()
                .any(|p| (p[0] - 300.0).abs() < 30.0 && (p[2] - 100.0).abs() < 30.0),
            "{:?}",
            part.points
        );
        assert!(
            part.length_m > 200.0 && part.length_m < 330.0,
            "{}",
            part.length_m
        );
        // The GPX heights carry over.
        assert!(part.stored.points.iter().all(|p| p.y.is_some()));
        // About as long as the GPS track, not the 200 m detour longer.
        assert!(
            (r.plan.length_m() - r.gps_length_m).abs() < 60.0,
            "{}",
            r.summary()
        );
        assert!(r.off_road.iter().any(|o| o.max_distance_m > 50.0));
        // The stored route keeps the part and resolves to the same plan.
        let stored = GraphRoute::from_plan(&r.plan, &net);
        assert!(stored.has_tracks());
        assert_eq!(stored.resolve(&net).unwrap(), r.plan);
        // The plain matcher goes round on the roads instead.
        let plain = match_track(&net, &pts, "shortcut", &MatchParams::default()).unwrap();
        assert!(plain.plan.tracks.is_empty());
    }

    /// A shortcut across the switchbacks it cuts crosses a road on its
    /// way: one off-road part over the crossing, not two parts and a
    /// stretch of road between (the Triesenberg GPX, spec 2.7).
    #[test]
    fn a_shortcut_crossing_a_road_stays_one_off_road_part() {
        let net = grid();
        let line = [[0.0, 0.0], [100.0, 0.0], [100.0, 400.0], [400.0, 400.0]];
        let pts = sample(&line, 10.0, 1.0);
        let ele = vec![None; pts.len()];
        let r = match_with_tracks(&net, &pts, &ele, "x", &MatchParams::default()).unwrap();
        assert_eq!(r.plan.tracks.len(), 1, "{}", r.summary());
        let part = r.plan.track(0).unwrap();
        assert!(part.length_m > 380.0, "{}", part.length_m);
        // GPS drifting 35 m beside a road, again and again: no part (the
        // track starts and ends on the road: an off-road start or end of
        // any length would be kept, 2.7 Q1 (b)).
        let mut pts = sample(&[[0.0, 0.0], [600.0, 0.0]], 10.0, 0.0);
        for (i, p) in pts.iter_mut().enumerate() {
            if matches!(i % 7, 2 | 3) {
                p[1] = -35.0;
            }
        }
        let ele = vec![None; pts.len()];
        let r = match_with_tracks(&net, &pts, &ele, "x", &MatchParams::default()).unwrap();
        assert!(r.plan.tracks.is_empty(), "{}", r.summary());
    }

    #[test]
    fn short_excursions_stay_on_the_roads() {
        let net = grid();
        // 40 m north of the road for 50 m: GPS noise or a lay-by.
        let mut pts = sample(&[[0.0, 0.0], [600.0, 0.0]], 10.0, 0.0);
        for p in pts.iter_mut().skip(20).take(5) {
            p[1] = -40.0;
        }
        let ele = vec![None; pts.len()];
        let r = match_with_tracks(&net, &pts, &ele, "x", &MatchParams::default()).unwrap();
        assert!(r.plan.tracks.is_empty(), "{}", r.summary());
    }

    /// The top row with three excursions north of it (no road there):
    /// 60 m at 28 m from the road, 100 m at 35 m and 150 m at 60 m, with
    /// 90 m of road between them.
    fn three_excursions() -> Vec<[f64; 2]> {
        let mut pts = sample(&[[0.0, 0.0], [600.0, 0.0]], 10.0, 0.0);
        for p in &mut pts {
            let x = p[0];
            if (20.0..=80.0).contains(&x) {
                p[1] = -28.0;
            } else if (190.0..=290.0).contains(&x) {
                p[1] = -35.0;
            } else if (400.0..=550.0).contains(&x) {
                p[1] = -60.0;
            }
        }
        pts
    }

    /// The import dialog's off-road rule (2.7 Q3 (d)): 50 m / 25 m makes
    /// all three excursions off-road parts, the default 80 m / 30 m two,
    /// 120 m / 40 m only the clear one; the plan keeps the rule.
    #[test]
    fn the_off_road_rule_decides_which_stretches_become_parts() {
        let net = grid();
        let pts = three_excursions();
        let ele = vec![None; pts.len()];
        for (min_m, away_m, parts) in [(50.0, 25.0, 3), (80.0, 30.0, 2), (120.0, 40.0, 1)] {
            let rule = OffRoadRule::new(min_m, away_m);
            let params = MatchParams::default().with_rule(rule);
            assert_eq!(params.rule(), rule);
            let r = match_with_tracks(&net, &pts, &ele, "x", &params).unwrap();
            assert_eq!(
                r.plan.route_tracks().len(),
                parts,
                "{min_m} / {away_m}: {}",
                r.summary()
            );
            assert_eq!(r.plan.off_road, rule);
            // Stored with the route, so a re-match uses it again.
            let text = GraphRoute::from_plan(&r.plan, &net).to_text(None);
            let (back, _) = GraphRoute::parse(&text).unwrap();
            assert_eq!(back.off_road, rule, "{text}");
            assert_eq!(back.resolve(&net).unwrap().off_road, rule);
            assert_eq!(text.contains("offroad "), !rule.is_default(), "{text}");
            if !rule.is_default() {
                assert!(r.summary().contains(&rule.to_string()), "{}", r.summary());
            }
        }
        // The default parameters are 80 m / 30 m.
        assert_eq!(MatchParams::default().rule(), OffRoadRule::default());
        assert_eq!(
            OffRoadRule::default(),
            OffRoadRule {
                min_m: 80.0,
                away_m: 30.0
            }
        );
    }

    /// A GPX that starts in a car park and ends on a hill away from every
    /// road starts and ends with off-road parts (2.7 Q1 (b)), of any
    /// length; the report lists them instead of leaving them out.
    #[test]
    fn a_track_starting_and_ending_off_the_road_keeps_both_ends() {
        let net = grid();
        let line = [
            [80.0, -150.0],
            [100.0, -60.0],
            [100.0, 0.0],
            [400.0, 0.0],
            [440.0, -40.0],
            [470.0, -45.0],
        ];
        let pts = sample(&line, 10.0, 1.0);
        let ele = vec![Some(500.0); pts.len()];
        let r = match_with_tracks(&net, &pts, &ele, "car park", &MatchParams::default()).unwrap();
        assert!(r.plan.starts_off_road(), "{}", r.summary());
        assert!(r.plan.ends_off_road(), "{}", r.summary());
        assert_eq!(r.plan.route_tracks().len(), 2);
        // The start at the GPX's first point, the finish at its last.
        let start = r.plan.start_point(&net);
        assert!(
            (start[0] - pts[0][0]).abs() < 0.01 && (start[2] - pts[0][1]).abs() < 0.01,
            "{start:?}"
        );
        let end = *r.plan.route_tracks()[1].points.last().unwrap();
        let last = *pts.last().unwrap();
        assert!((end[0] - last[0]).abs() < 0.01 && (end[2] - last[1]).abs() < 0.01);
        let summary = r.summary();
        assert!(summary.contains("off-road start 1"), "{summary}");
        assert!(summary.contains("off-road end 2"), "{summary}");
        assert!(!summary.contains("no road nearby"), "{summary}");
        assert!(!summary.contains("skipped"), "{summary}");
        // The whole track is ridden: the route about as long as it.
        assert!(
            (r.plan.length_m() - r.gps_length_m).abs() < 40.0,
            "{summary}"
        );
        // Stored and read back, the same plan.
        let stored = GraphRoute::from_plan(&r.plan, &net);
        let (back, _) = GraphRoute::parse(&stored.to_text(None)).unwrap();
        let again = back.resolve(&net).unwrap();
        assert!(again.starts_off_road() && again.ends_off_road());
        assert!((again.length_m() - r.plan.length_m()).abs() < 0.5);
        // A short one (25 m in a farmyard 35 m off the road) starts it too.
        let line = [[100.0, -35.0], [100.0, -60.0], [100.0, 0.0], [400.0, 0.0]];
        let pts = sample(&line, 10.0, 0.0);
        let ele = vec![None; pts.len()];
        let r = match_with_tracks(&net, &pts, &ele, "yard", &MatchParams::default()).unwrap();
        assert!(r.plan.starts_off_road(), "{}", r.summary());
        assert!(!r.plan.ends_off_road());
    }

    #[test]
    fn disconnected_roads_break_the_match() {
        // Two separate roads 1 km apart, the track jumps from one to the other.
        let net = RoadNetwork::new(graph(
            &[[0.0, 0.0], [500.0, 0.0], [3000.0, 0.0], [3500.0, 0.0]],
            &[(0, 1), (2, 3)],
        ));
        let mut pts = sample(&[[0.0, 0.0], [500.0, 0.0]], 10.0, 0.0);
        pts.extend(sample(&[[3000.0, 0.0], [3500.0, 0.0]], 10.0, 0.0));
        let err = match_track(&net, &pts, "x", &MatchParams::default()).unwrap_err();
        assert!(matches!(err, MatchError::Broken { .. }), "{err:?}");
        assert!(err.to_string().contains("do not connect"));
    }

    #[test]
    fn routes_survive_a_rebuild_by_id_or_by_rematching() {
        use crate::graph_route::GraphRoute;
        let old = grid();
        let line = [[20.0, 0.0], [400.0, 0.0], [400.0, 300.0]];
        let r = match_track(
            &old,
            &sample(&line, 8.0, 3.0),
            "kept",
            &MatchParams::default(),
        )
        .unwrap();
        let stored = GraphRoute::from_plan(&r.plan, &old);
        // Same graph rebuilt: the stable IDs still fit.
        let o = Projection::local(47.1, 9.5);
        let same = grid();
        assert!(matches!(
            carry_over(&stored, &old, o, &same, o).unwrap(),
            CarriedOver::Kept(_)
        ));
        // Rebuilt from newer data: the edge 1-2 got a new ID (e.g. split
        // way) – re-matched from the old geometry, onto the same roads.
        let mut g = old.graph().clone();
        let (e12, _) = edge(&old, 1, 2);
        g.edges[e12].id = EdgeId(777_777);
        let new = RoadNetwork::new(g);
        match carry_over(&stored, &old, o, &new, o).unwrap() {
            CarriedOver::Rematched { why, report } => {
                assert!(matches!(why, RouteBreak::MissingEdge { .. }), "{why:?}");
                assert_eq!(edges_of(&report.plan), edges_of(&r.plan));
                assert!((report.plan.length_m() - r.plan.length_m()).abs() < 3.0);
            }
            other => panic!("{other:?}"),
        }
        // The road is gone entirely: an error to report.
        let gone = RoadNetwork::new(graph(&[[5000.0, 0.0], [5400.0, 0.0]], &[(0, 1)]));
        assert!(carry_over(&stored, &old, o, &gone, o).is_err());
    }

    #[test]
    fn gpx_fixture_matches_after_projection() {
        // The fixture was sampled along the grid's roads around 47.1 N 9.5 E.
        let text = include_str!("../tests/fixtures/grid-ride.gpx");
        let gpx = Gpx::parse(text).unwrap();
        let net = grid();
        let r = match_gpx(
            &net,
            &gpx,
            Projection::local(47.1, 9.5),
            "fixture",
            &MatchParams::default(),
        )
        .unwrap();
        assert!(r.off_road.is_empty(), "{}", r.summary());
        assert_eq!(edges_of(&r.plan)[0], edge(&net, 0, 1));
        assert!(r.gps_length_m > 500.0);
        // The stored route refers to stable edge IDs.
        let stored = crate::graph_route::GraphRoute::from_plan(&r.plan, &net);
        assert!(matches!(
            stored.steps[0],
            crate::graph_route::RouteStep::Edge { id: EdgeId(_), .. }
        ));
        assert_eq!(stored.resolve(&net).unwrap(), r.plan);
    }

    fn polyline_length(line: &[[f64; 2]]) -> f64 {
        line.windows(2).map(|w| dist2(w[0], w[1]).sqrt()).sum()
    }

    #[test]
    fn a_repository_route_on_the_roads_matches_strictly() {
        let net = grid();
        let line = [[0.0, 0.0], [400.0, 0.0], [400.0, 400.0]];
        let r = match_strict(
            &net,
            &sample(&line, 10.0, 0.0),
            polyline_length(&line),
            "Ada's corner",
            &MatchParams::default(),
            &StrictParams::default(),
        )
        .unwrap();
        assert!((r.plan.length_m() - 800.0).abs() < 1.0, "{}", r.summary());
    }

    #[test]
    fn a_repository_route_off_the_roads_fails_naming_the_points() {
        let net = grid();
        // East along the top row, then 120 m south of the roads (between
        // rows 0 and 1 the grid has no road), back up to the road at 600.
        let line = [
            [0.0, 0.0],
            [200.0, 0.0],
            [300.0, 100.0],
            [400.0, 100.0],
            [600.0, 0.0],
        ];
        let errs = match_strict(
            &net,
            &sample(&line, 10.0, 0.0),
            polyline_length(&line),
            "Bea's shortcut",
            &MatchParams::default(),
            &StrictParams::default(),
        )
        .unwrap_err();
        assert!(
            errs.iter()
                .any(|m| m.point.is_some() && m.why.contains("road")),
            "{errs:?}"
        );
        // Allowed off-road parts (routes with marked off-road steps) pass
        // that check.
        let lenient = StrictParams {
            allow_off_road: true,
            max_length_share: 1.0,
            ..StrictParams::default()
        };
        assert!(
            match_strict(
                &net,
                &sample(&line, 10.0, 0.0),
                polyline_length(&line),
                "Bea's shortcut",
                &MatchParams::default(),
                &lenient,
            )
            .is_ok()
        );
    }

    #[test]
    fn a_repository_route_whose_road_is_gone_fails_at_the_gap() {
        // Only the top row's first edge and an edge 2 km away: nothing
        // connects them.
        let net = RoadNetwork::new(graph(
            &[[0.0, 0.0], [200.0, 0.0], [2200.0, 0.0], [2400.0, 0.0]],
            &[(0, 1), (2, 3)],
        ));
        let line = [[0.0, 0.0], [2400.0, 0.0]];
        let errs = match_strict(
            &net,
            &sample(&line, 10.0, 0.0),
            2400.0,
            "Cy's gap",
            &MatchParams::default(),
            &StrictParams::default(),
        )
        .unwrap_err();
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert!(errs[0].point.is_some(), "{errs:?}");
        assert!(errs[0].why.contains("do not connect"), "{errs:?}");
    }

    #[test]
    fn a_repository_route_much_longer_on_the_roads_fails() {
        let net = grid();
        let line = [[0.0, 0.0], [400.0, 0.0], [400.0, 400.0]];
        // The GPX claims 500 m; the roads make 800 m.
        let errs = match_strict(
            &net,
            &sample(&line, 10.0, 0.0),
            500.0,
            "Dee's detour",
            &MatchParams::default(),
            &StrictParams::default(),
        )
        .unwrap_err();
        assert!(errs[0].why.contains("0.80 km"), "{errs:?}");
    }
}
