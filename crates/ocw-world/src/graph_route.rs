//! Routes on the road graph (spec §2.7, §4.7): an ordered list of edges
//! with their riding direction, referenced by **stable edge ID** (§4.4),
//! so a route survives a package rebuild; explicit U-turns for
//! out-and-back routes (§2.2.2); a loop flag for laps.
//!
//! - [`GraphRoute`] is the stored form (package section `ROUT`, or a
//!   standalone `ocw-graph-route 1` text file naming its package).
//! - [`RoutePlan`] is the same route resolved against a [`RoadNetwork`]
//!   (edge indices), checked for continuity; riders follow it with the
//!   free-ride path machinery ([`crate::RidePath::with_plan`]).
//!
//! Text format:
//!
//! ```text
//! ocw-graph-route 1
//! name Vaduz loop
//! package Liechtenstein 9f3c2a01b2c3d4e5   # package name and graph fingerprint (hex)
//! loop yes                                 # optional: the end joins the start (laps)
//! edge 1234567890 0.0 312.5                # stable ID, from / to metres from its first vertex
//! turn                                     # a U-turn where the previous edge step ends
//! edge 1234567890 312.5 0.0
//! ```
//!
//! **Off-road parts** (spec 2.2.1 *Off-road parts of a route*, 4.4; M7):
//! a `track` step is a polyline between two matched road parts – where a
//! GPX track leaves the roads of the package (a path the package does not
//! have, a meadow). It names where it leaves the previous edge step and
//! joins the next one, then lists its points (local metres, x east,
//! z south; the height y and the surface optional – the server fills both
//! from the world's terrain and land cover where the world has them, else
//! the height comes from the GPX):
//!
//! ```text
//! edge 1234567890 0.0 180.0
//! track from 1234567890 180.0 to 2233445566 40.0
//! point 120.5 -310.2 455.1 grass
//! point 131.0 -322.8 456.0 forest_floor
//! edge 2233445566 40.0 300.0
//! ```
//!
//! Riders ride a track step like a path through the terrain
//! ([`TrackPart`], [`Segment::Track`] in the path). An app that does not
//! know `track` lines refuses the file ("unknown line"); a server refuses
//! older apps with a message instead (spec 6.2 *Rooms*,
//! `Hello.route_tracks`).

use std::sync::Arc;

use crate::graph::EdgeId;
use crate::network::RoadNetwork;
use crate::path::{Segment, TurnReason};
use crate::surface::Surface;

/// One step of a stored route.
#[derive(Debug, Clone, PartialEq)]
pub enum RouteStep {
    /// Along the edge with stable ID `id` from `from_m` to `to_m` (metres
    /// from its first vertex; `from_m > to_m` = against its direction).
    Edge { id: EdgeId, from_m: f64, to_m: f64 },
    /// A U-turn where the previous step ends.
    Turnaround,
    /// An off-road part: a polyline from where the previous edge step ends
    /// to where the next one starts (see the module).
    Track(TrackStep),
}

/// A point of an off-road part as stored: local metres, and the height
/// and the surface where they are known.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackPoint {
    pub x: f64,
    pub z: f64,
    /// Height (m): from the world's terrain, else from the GPX; `None`:
    /// interpolated between the known heights (the road's at the ends).
    pub y: Option<f64>,
    /// The ground under it (the world's land cover); `None`: grass.
    pub surface: Option<Surface>,
}

/// An off-road part of a stored route.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackStep {
    /// The points between the two road parts (the ends on the roads are
    /// added from `from_edge` / `to_edge` when the route is resolved).
    pub points: Vec<TrackPoint>,
    /// Where it leaves the road: the previous edge step's edge and the
    /// metres along it where that step ends. `None` would be a part that
    /// starts the route, which this version refuses ([`RouteBreak::Track`]).
    pub from_edge: Option<(EdgeId, f64)>,
    /// Where it joins the road: the next edge step's edge and where that
    /// step starts (`None`: a part that ends the route, refused too).
    pub to_edge: Option<(EdgeId, f64)>,
}

impl TrackStep {
    /// Fills the heights and surfaces from the world's ground (terrain and
    /// land cover, [`crate::ground::GroundMap`]) where it covers a point;
    /// elsewhere the stored height (the GPX's) stays.
    pub fn fill_from_ground(&mut self, ground: &crate::ground::GroundMap) {
        for p in &mut self.points {
            if let Some(h) = ground.height(p.x, p.z) {
                p.y = Some(h);
            }
            if let Some(c) = ground.cover(p.x, p.z) {
                p.surface = Some(c.surface());
            }
        }
    }

    /// Horizontal length of the stored points (m; without the joins to
    /// the roads).
    pub fn length_m(&self) -> f64 {
        self.points
            .windows(2)
            .map(|w| (w[1].x - w[0].x).hypot(w[1].z - w[0].z))
            .sum()
    }
}

/// An off-road part resolved against a road network: the polyline riders
/// ride, from the road point where it leaves to the one where it joins.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackPart {
    /// Points (x, y, z), smoothed; the first and last on the roads.
    pub points: Vec<[f64; 3]>,
    /// The surface from each point on.
    pub surfaces: Vec<Surface>,
    /// Edge index and metres along it where the part leaves / joins.
    pub from: (usize, f64),
    pub to: (usize, f64),
    /// Horizontal length (m), as the path measures it.
    pub length_m: f64,
    /// The stored form it was resolved from.
    pub stored: TrackStep,
}

/// Width a rider has on an off-road part (m): a track through the terrain.
pub const TRACK_WIDTH_M: f64 = 3.0;
/// Farthest the first / last point of an off-road part may lie from the
/// road point it leaves / joins (m).
pub const TRACK_JOIN_MAX_M: f64 = 120.0;

impl TrackPart {
    /// The surface at `s` metres along the part.
    pub fn surface_at(&self, s: f64) -> Surface {
        let mut acc = 0.0;
        for (i, w) in self.points.windows(2).enumerate() {
            acc += (w[1][0] - w[0][0]).hypot(w[1][2] - w[0][2]);
            if acc > s {
                return self.surfaces[i];
            }
        }
        self.surfaces.last().copied().unwrap_or(Surface::Grass)
    }
}

fn horizontal_len(pts: &[[f64; 3]]) -> f64 {
    pts.windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][2] - w[0][2]))
        .sum()
}

/// Smooths a polyline (Chaikin's corner cutting, `rounds` times), keeping
/// its ends: GPS zigzags become curves a rider can follow.
fn smooth(pts: Vec<([f64; 3], Surface)>, rounds: usize) -> Vec<([f64; 3], Surface)> {
    let mut pts = pts;
    for _ in 0..rounds {
        if pts.len() < 3 {
            break;
        }
        let n = pts.len();
        let mut out = vec![pts[0]];
        for (i, w) in pts.windows(2).enumerate() {
            let (a, b) = (w[0].0, w[1].0);
            if i > 0 {
                out.push((std::array::from_fn(|k| 0.75 * a[k] + 0.25 * b[k]), w[0].1));
            }
            if i + 2 < n {
                out.push((std::array::from_fn(|k| 0.25 * a[k] + 0.75 * b[k]), w[0].1));
            }
        }
        out.push(pts[n - 1]);
        pts = out;
    }
    pts
}

/// Resolves stored off-road part `t` (route step `step`) on `net`.
fn resolve_track(net: &RoadNetwork, step: usize, t: &TrackStep) -> Result<TrackPart, RouteBreak> {
    let anchor = |a: Option<(EdgeId, f64)>| -> Result<(usize, f64, [f64; 3]), RouteBreak> {
        let (id, m) = a.ok_or(RouteBreak::Track { step })?;
        let e = net
            .edge_index(id)
            .ok_or(RouteBreak::MissingEdge { step, id })?;
        let g = net.geometry(e);
        let m = m.clamp(0.0, g.length());
        Ok((e, m, g.point_at(m)))
    };
    let (fe, fm, fp) = anchor(t.from_edge)?;
    let (te, tm, tp) = anchor(t.to_edge)?;
    let near = |a: [f64; 3], p: &TrackPoint| (a[0] - p.x).hypot(a[2] - p.z) <= TRACK_JOIN_MAX_M;
    if let (Some(first), Some(last)) = (t.points.first(), t.points.last())
        && (!near(fp, first) || !near(tp, last))
    {
        return Err(RouteBreak::Track { step });
    }
    // The road ends, the stored points between (none closer than 0.5 m).
    let mut flat: Vec<([f64; 2], Option<f64>, Surface)> =
        vec![([fp[0], fp[2]], Some(fp[1]), Surface::Grass)];
    for p in &t.points {
        let last = flat.last().expect("not empty").0;
        if (p.x - last[0]).hypot(p.z - last[1]) < 0.5 {
            continue;
        }
        flat.push(([p.x, p.z], p.y, p.surface.unwrap_or(Surface::Grass)));
    }
    let last = flat.last().expect("not empty").0;
    if flat.len() > 1 && (tp[0] - last[0]).hypot(tp[2] - last[1]) < 0.5 {
        flat.pop();
    }
    flat.push(([tp[0], tp[2]], Some(tp[1]), Surface::Grass));
    // The first stretch rides the ground of the first stored point.
    if flat.len() > 2 {
        flat[0].2 = flat[1].2;
    }
    // Missing heights: linear between the known ones by distance.
    let mut cum = vec![0.0];
    for w in flat.windows(2) {
        let d = (w[1].0[0] - w[0].0[0]).hypot(w[1].0[1] - w[0].0[1]);
        cum.push(cum.last().expect("not empty") + d);
    }
    let known: Vec<(f64, f64)> = flat
        .iter()
        .zip(&cum)
        .filter_map(|(p, &c)| p.1.map(|h| (c, h)))
        .collect();
    let height = |c: f64| -> f64 {
        let i = known.partition_point(|k| k.0 <= c);
        match (i.checked_sub(1).map(|j| known[j]), known.get(i)) {
            (Some(a), Some(b)) if b.0 > a.0 => a.1 + (b.1 - a.1) * (c - a.0) / (b.0 - a.0),
            (Some(a), _) => a.1,
            (None, Some(b)) => b.1,
            (None, None) => 0.0,
        }
    };
    let mut ys: Vec<f64> = flat
        .iter()
        .zip(&cum)
        .map(|(p, &c)| p.1.unwrap_or_else(|| height(c)))
        .collect();
    ease_ends(&mut ys, &cum, TRACK_MAX_GRADE);
    let pts: Vec<([f64; 3], Surface)> = flat
        .iter()
        .zip(&ys)
        .map(|(p, &y)| ([p.0[0], y, p.0[1]], p.2))
        .collect();
    let pts = smooth(pts, 2);
    let points: Vec<[f64; 3]> = pts.iter().map(|p| p.0).collect();
    let surfaces = pts.iter().map(|p| p.1).collect();
    let length_m = horizontal_len(&points);
    Ok(TrackPart {
        points,
        surfaces,
        from: (fe, fm),
        to: (te, tm),
        length_m,
        stored: t.clone(),
    })
}

/// Steepest grade of an off-road part's first and last step off the
/// road (rise over run). The terrain beside a road on a hillside lies
/// metres above or below it (the road's cut and fill): the part would
/// start with a wall. [`ease_ends`] spreads the excess over the part's
/// first and last metres; in between it follows the terrain.
pub const TRACK_MAX_GRADE: f64 = 0.20;

/// Spreads a step off the road steeper than `grade` (`ys`: heights at the
/// distances `cum`, the first and last on the roads, fixed) over the
/// metres after it: the first step off the road climbs at `grade`, the
/// rest of the excess fades out at three quarters of `grade` on top of
/// the terrain's own slope (at least over 20 m, at most half the part).
fn ease_ends(ys: &mut [f64], cum: &[f64], grade: f64) {
    let n = ys.len();
    if n < 3 {
        return;
    }
    let len = cum[n - 1];
    let fixed = ys.to_vec();
    for start in [true, false] {
        let (road, next) = if start { (0, 1) } else { (n - 1, n - 2) };
        let from_end = |i: usize| if start { cum[i] } else { len - cum[i] };
        let d = from_end(next);
        let rise = fixed[next] - fixed[road];
        let excess = rise.signum() * (rise.abs() - grade * d).max(0.0);
        if excess == 0.0 {
            continue;
        }
        let fade = (excess.abs() / (0.75 * grade)).clamp(20.0, (len / 2.0).max(20.0));
        for (i, y) in ys.iter_mut().enumerate().take(n - 1).skip(1) {
            let t = ((from_end(i) - d) / fade).clamp(0.0, 1.0);
            *y -= excess * (1.0 - t);
        }
    }
}

/// A route as stored in a package or a route file.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphRoute {
    pub name: String,
    pub steps: Vec<RouteStep>,
    /// The last step ends where the first starts: ridden in laps.
    pub is_loop: bool,
}

/// Why a stored route does not fit a road graph (e.g. after a rebuild from
/// newer OSM data, spec §4.4: "the world builder flags any that break").
#[derive(Debug, Clone, PartialEq)]
pub enum RouteBreak {
    /// The route has no edge step.
    Empty,
    /// Step `step` names an edge the graph does not have.
    MissingEdge { step: usize, id: EdgeId },
    /// Step `step` does not start where the previous one ends.
    Gap { step: usize },
    /// A U-turn that is not followed by the same edge the other way.
    BadTurn { step: usize },
    /// An off-road part that does not lie between two edge steps, or does
    /// not start / end where they do.
    Track { step: usize },
}

impl std::fmt::Display for RouteBreak {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "the route has no edges"),
            Self::MissingEdge { step, id } => {
                write!(f, "step {step}: edge {} is not in the road graph", id.0)
            }
            Self::Gap { step } => {
                write!(f, "step {step} does not start where the previous step ends")
            }
            Self::BadTurn { step } => write!(
                f,
                "step {step}: a U-turn must be followed by the same edge the other way"
            ),
            Self::Track { step } => write!(
                f,
                "step {step}: an off-road part must lie between two road steps, from where the one before ends to where the one after starts"
            ),
        }
    }
}

/// Metres two route positions may differ and still join (rounding).
const JOIN_TOLERANCE_M: f64 = 0.5;

impl GraphRoute {
    /// Resolves the route against `net`: edge indices, continuity checked.
    pub fn resolve(&self, net: &RoadNetwork) -> Result<RoutePlan, RouteBreak> {
        let mut steps = Vec::with_capacity(self.steps.len());
        let mut tracks = Vec::new();
        for (i, s) in self.steps.iter().enumerate() {
            steps.push(match *s {
                RouteStep::Track(ref t) => {
                    tracks.push(resolve_track(net, i, t)?);
                    Segment::Track(tracks.len() as u32 - 1)
                }
                RouteStep::Edge { id, from_m, to_m } => {
                    let edge = net
                        .edge_index(id)
                        .ok_or(RouteBreak::MissingEdge { step: i, id })?;
                    let len = net.geometry(edge).length();
                    Segment::Edge {
                        edge,
                        from_m: from_m.clamp(0.0, len),
                        to_m: to_m.clamp(0.0, len),
                    }
                }
                RouteStep::Turnaround => Segment::Turnaround(TurnReason::Manual),
            });
        }
        RoutePlan::with_tracks(net, self.name.clone(), steps, tracks, self.is_loop)
    }

    /// Whether the route has off-road parts (older apps cannot ride it).
    pub fn has_tracks(&self) -> bool {
        self.steps.iter().any(|s| matches!(s, RouteStep::Track(_)))
    }

    /// Fills every off-road part's heights and surfaces from the world's
    /// ground ([`TrackStep::fill_from_ground`]).
    pub fn fill_tracks_from_ground(&mut self, ground: &crate::ground::GroundMap) {
        for s in &mut self.steps {
            if let RouteStep::Track(t) = s {
                t.fill_from_ground(ground);
            }
        }
    }

    /// The stored form of a plan on `net`.
    pub fn from_plan(plan: &RoutePlan, net: &RoadNetwork) -> Self {
        Self {
            name: plan.name.clone(),
            steps: plan
                .steps
                .iter()
                .map(|s| match *s {
                    Segment::Edge { edge, from_m, to_m } => RouteStep::Edge {
                        id: net.edge(edge).id,
                        from_m,
                        to_m,
                    },
                    Segment::Turnaround(_) => RouteStep::Turnaround,
                    // As stored (not the smoothed line: resolving again
                    // gives the same part).
                    Segment::Track(i) => RouteStep::Track(plan.tracks[i as usize].stored.clone()),
                })
                .collect(),
            is_loop: plan.is_loop,
        }
    }

    /// The text form; `package` names the package and its graph
    /// fingerprint ([`crate::graph::RoadGraph::fingerprint`]).
    pub fn to_text(&self, package: Option<(&str, u64)>) -> String {
        let mut s = format!("ocw-graph-route 1\nname {}\n", self.name.replace('\n', " "));
        if let Some((name, fp)) = package {
            s.push_str(&format!("package {} {fp:016x}\n", name.replace(' ', "_")));
        }
        if self.is_loop {
            s.push_str("loop yes\n");
        }
        for step in &self.steps {
            match step {
                RouteStep::Edge { id, from_m, to_m } => {
                    s.push_str(&format!("edge {} {from_m:.2} {to_m:.2}\n", id.0));
                }
                RouteStep::Turnaround => s.push_str("turn\n"),
                RouteStep::Track(t) => {
                    s.push_str("track");
                    if let Some((id, m)) = t.from_edge {
                        s.push_str(&format!(" from {} {m:.2}", id.0));
                    }
                    if let Some((id, m)) = t.to_edge {
                        s.push_str(&format!(" to {} {m:.2}", id.0));
                    }
                    s.push('\n');
                    for p in &t.points {
                        s.push_str(&format!("point {:.2} {:.2}", p.x, p.z));
                        match (p.y, p.surface) {
                            (Some(y), Some(f)) => s.push_str(&format!(" {y:.2} {}", f.name())),
                            (Some(y), None) => s.push_str(&format!(" {y:.2}")),
                            (None, Some(f)) => s.push_str(&format!(" - {}", f.name())),
                            (None, None) => {}
                        }
                        s.push('\n');
                    }
                }
            }
        }
        s
    }

    /// Parses the text form; returns the route and the package line (name,
    /// fingerprint) if present.
    pub fn parse(text: &str) -> Result<(Self, Option<(String, u64)>), String> {
        let mut lines = text
            .lines()
            .map(|l| l.split('#').next().unwrap_or("").trim())
            .filter(|l| !l.is_empty());
        if lines.next() != Some("ocw-graph-route 1") {
            return Err("not an ocw-graph-route 1 file".into());
        }
        let mut route = GraphRoute {
            name: String::new(),
            steps: Vec::new(),
            is_loop: false,
        };
        let mut package = None;
        for line in lines {
            let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
            let rest = rest.trim();
            match key {
                "name" => route.name = rest.to_string(),
                "package" => {
                    let (n, fp) = rest
                        .rsplit_once(' ')
                        .ok_or_else(|| format!("expected `package NAME HASH`: {line}"))?;
                    let fp = u64::from_str_radix(fp.trim(), 16)
                        .map_err(|e| format!("package hash {fp}: {e}"))?;
                    package = Some((n.trim().replace('_', " "), fp));
                }
                "loop" => route.is_loop = matches!(rest, "yes" | "true" | "1"),
                "turn" => route.steps.push(RouteStep::Turnaround),
                "track" => {
                    let v: Vec<&str> = rest.split_whitespace().collect();
                    let mut t = TrackStep {
                        points: Vec::new(),
                        from_edge: None,
                        to_edge: None,
                    };
                    for w in v.chunks(3) {
                        let [which, id, m] = w else {
                            return Err(format!("expected `track from ID M to ID M`: {line}"));
                        };
                        let a = (
                            EdgeId(id.parse().map_err(|e| format!("{id}: {e}"))?),
                            m.parse::<f64>().map_err(|e| format!("{m}: {e}"))?,
                        );
                        match *which {
                            "from" => t.from_edge = Some(a),
                            "to" => t.to_edge = Some(a),
                            w => return Err(format!("expected `from` or `to`, not {w}: {line}")),
                        }
                    }
                    route.steps.push(RouteStep::Track(t));
                }
                "point" => {
                    let Some(RouteStep::Track(t)) = route.steps.last_mut() else {
                        return Err(format!("a point outside a track: {line}"));
                    };
                    let v: Vec<&str> = rest.split_whitespace().collect();
                    if !(2..=4).contains(&v.len()) {
                        return Err(format!("expected `point X Z [Y [SURFACE]]`: {line}"));
                    }
                    let num = |t: &str| t.parse::<f64>().map_err(|e| format!("{t}: {e}"));
                    t.points.push(TrackPoint {
                        x: num(v[0])?,
                        z: num(v[1])?,
                        y: match v.get(2) {
                            None | Some(&"-") => None,
                            Some(y) => Some(num(y)?),
                        },
                        surface: match v.get(3) {
                            None => None,
                            Some(f) => Some(
                                Surface::parse(f).ok_or_else(|| format!("unknown surface {f}"))?,
                            ),
                        },
                    });
                }
                "edge" => {
                    let v: Vec<&str> = rest.split_whitespace().collect();
                    let [id, a, b] = v[..] else {
                        return Err(format!("expected `edge ID FROM TO`: {line}"));
                    };
                    let num = |t: &str| t.parse::<f64>().map_err(|e| format!("{t}: {e}"));
                    route.steps.push(RouteStep::Edge {
                        id: EdgeId(id.parse().map_err(|e| format!("{id}: {e}"))?),
                        from_m: num(a)?,
                        to_m: num(b)?,
                    });
                }
                _ => return Err(format!("unknown line: {line}")),
            }
        }
        if route.steps.is_empty() {
            return Err("the route has no edges".into());
        }
        Ok((route, package))
    }
}

/// A route resolved against a road network: what riders follow.
#[derive(Debug, Clone, PartialEq)]
pub struct RoutePlan {
    pub name: String,
    /// Edge steps (edge indices) and U-turns, continuous; the first may
    /// start and the last end part-way along an edge.
    pub steps: Vec<Segment>,
    pub is_loop: bool,
    /// The off-road parts ([`Segment::Track`] indexes them).
    pub tracks: Arc<Vec<TrackPart>>,
    /// Route distance where each step starts, and the total length.
    starts_m: Vec<f64>,
    length_m: f64,
}

impl RoutePlan {
    /// A plan from resolved steps; checks that each step starts where the
    /// previous one ends (and U-turns reverse the same edge).
    pub fn new(
        net: &RoadNetwork,
        name: impl Into<String>,
        steps: Vec<Segment>,
        is_loop: bool,
    ) -> Result<Self, RouteBreak> {
        Self::with_tracks(net, name, steps, Vec::new(), is_loop)
    }

    /// [`Self::new`] with off-road parts: `tracks[i]` is the part of
    /// [`Segment::Track`]`(i)`; each lies between two edge steps and
    /// starts / ends where they do.
    pub fn with_tracks(
        net: &RoadNetwork,
        name: impl Into<String>,
        steps: Vec<Segment>,
        tracks: Vec<TrackPart>,
        is_loop: bool,
    ) -> Result<Self, RouteBreak> {
        if !steps.iter().any(|s| matches!(s, Segment::Edge { .. })) {
            return Err(RouteBreak::Empty);
        }
        match steps[0] {
            Segment::Turnaround(_) => return Err(RouteBreak::BadTurn { step: 0 }),
            Segment::Track(_) => return Err(RouteBreak::Track { step: 0 }),
            Segment::Edge { .. } => {}
        }
        if matches!(steps.last(), Some(Segment::Track(_))) {
            return Err(RouteBreak::Track {
                step: steps.len() - 1,
            });
        }
        let part = |i: u32| tracks.get(i as usize);
        for i in 1..steps.len() {
            let ok = match (steps[i - 1], steps[i]) {
                (Segment::Edge { edge, to_m, .. }, Segment::Track(t)) => part(t).is_some_and(|p| {
                    p.from.0 == edge && (p.from.1 - to_m).abs() <= JOIN_TOLERANCE_M
                }),
                (Segment::Track(t), Segment::Edge { edge, from_m, .. }) => part(t)
                    .is_some_and(|p| p.to.0 == edge && (p.to.1 - from_m).abs() <= JOIN_TOLERANCE_M),
                (_, Segment::Track(_)) | (Segment::Track(_), _) => false,
                (Segment::Edge { .. }, Segment::Turnaround(_)) => {
                    matches!(steps.get(i + 1), Some(Segment::Edge { .. }))
                }
                (Segment::Turnaround(_), Segment::Edge { edge, from_m, to_m }) => {
                    let Some(Segment::Edge {
                        edge: pe,
                        from_m: pf,
                        to_m: pt,
                    }) = i.checked_sub(2).map(|k| steps[k])
                    else {
                        return Err(RouteBreak::BadTurn { step: i });
                    };
                    let reversed = (pt >= pf) != (to_m >= from_m);
                    if pe != edge || !reversed || (from_m - pt).abs() > JOIN_TOLERANCE_M {
                        return Err(RouteBreak::BadTurn { step: i });
                    }
                    true
                }
                (Segment::Turnaround(_), Segment::Turnaround(_)) => false,
                (a @ Segment::Edge { .. }, b @ Segment::Edge { .. }) => joins(net, a, b),
            };
            if !ok {
                return Err(match (steps[i - 1], steps[i]) {
                    (_, Segment::Track(_)) | (Segment::Track(_), _) => {
                        RouteBreak::Track { step: i }
                    }
                    (_, Segment::Turnaround(_)) => RouteBreak::BadTurn { step: i },
                    (_, Segment::Edge { .. }) => RouteBreak::Gap { step: i },
                });
            }
        }
        if matches!(steps.last(), Some(Segment::Turnaround(_))) {
            return Err(RouteBreak::BadTurn {
                step: steps.len() - 1,
            });
        }
        let mut starts_m = Vec::with_capacity(steps.len());
        let mut at = 0.0;
        for s in &steps {
            starts_m.push(at);
            match s {
                Segment::Edge { from_m, to_m, .. } => at += (to_m - from_m).abs(),
                Segment::Track(t) => at += tracks[*t as usize].length_m,
                Segment::Turnaround(_) => {}
            }
        }
        Ok(Self {
            name: name.into(),
            steps,
            is_loop,
            tracks: Arc::new(tracks),
            starts_m,
            length_m: at,
        })
    }

    /// Length of one lap (metres).
    pub fn length_m(&self) -> f64 {
        self.length_m
    }

    /// The plan with its off-road parts' heights and surfaces taken from
    /// the network's ground ([`TrackStep::fill_from_ground`]: the world's
    /// terrain and land cover where it covers them, else the stored – GPX
    /// – heights); unchanged without off-road parts or ground.
    pub fn with_ground(self, net: &RoadNetwork) -> Self {
        let Some(ground) = net.ground() else {
            return self;
        };
        if self.tracks.is_empty() {
            return self;
        }
        let mut r = GraphRoute::from_plan(&self, net);
        r.fill_tracks_from_ground(ground);
        r.resolve(net).unwrap_or(self)
    }

    /// The off-road part of [`Segment::Track`]`(i)`.
    pub fn track(&self, i: u32) -> Option<&TrackPart> {
        self.tracks.get(i as usize)
    }

    /// Length of the off-road parts of one lap (m).
    pub fn off_road_m(&self) -> f64 {
        self.tracks.iter().map(|t| t.length_m).sum()
    }

    /// Total climbing of one lap (m): the sum of the rises of the road
    /// profile along the steps, sampled every [`crate::graph::PROFILE_STEP_M`];
    /// 0 for edges without a profile.
    pub fn elevation_gain_m(&self, net: &RoadNetwork) -> f64 {
        let mut gain = 0.0;
        for s in &self.steps {
            if let Segment::Track(t) = *s {
                for w in self.tracks[t as usize].points.windows(2) {
                    gain += (w[1][1] - w[0][1]).max(0.0);
                }
                continue;
            }
            let Segment::Edge { edge, from_m, to_m } = *s else {
                continue;
            };
            let e = net.edge(edge);
            let len = (to_m - from_m).abs();
            let n = (len / crate::graph::PROFILE_STEP_M).ceil().max(1.0) as usize;
            let mut last: Option<f64> = None;
            for k in 0..=n {
                let d = from_m + (to_m - from_m) * k as f64 / n as f64;
                let Some(h) = e.height_at(d) else { break };
                if let Some(l) = last
                    && h > l
                {
                    gain += h - l;
                }
                last = Some(h);
            }
        }
        gain
    }

    /// Offline (spec 4.7.4 S-2): how far the route reaches from route
    /// distance `done_m` (in this lap) before a step leaves the tiles on
    /// the device ([`RoadNetwork::edge_cached`]) – where a rider following
    /// it turns – at most `max_m`; laps of a loop go on.
    pub fn cached_ahead_m(&self, net: &RoadNetwork, done_m: f64, max_m: f64) -> f64 {
        let mut base = 0.0;
        for lap in 0..1000u32 {
            for (i, s) in self.steps.iter().enumerate() {
                let end = base + self.start_of(i + 1);
                if end <= done_m && lap == 0 {
                    continue;
                }
                let start = base + self.start_of(i);
                if start - done_m >= max_m {
                    return max_m;
                }
                if let Segment::Edge { edge, .. } = *s
                    && !net.edge_cached(edge)
                {
                    return (start - done_m).max(0.0);
                }
            }
            if !self.is_loop || self.length_m <= 0.0 {
                return (base + self.length_m - done_m).clamp(0.0, max_m);
            }
            base += self.length_m;
        }
        max_m
    }

    /// Route distance where step `i` starts.
    pub fn start_of(&self, i: usize) -> f64 {
        self.starts_m.get(i).copied().unwrap_or(self.length_m)
    }

    /// Step `i` as ridden: on later laps the first step is the whole edge
    /// (the lap starts at its vertex).
    pub fn step(&self, net: &RoadNetwork, i: usize, lap: u32) -> Option<Segment> {
        let s = *self.steps.get(i)?;
        Some(match s {
            Segment::Edge { edge, from_m, to_m } if i == 0 && lap > 0 => {
                Segment::whole(net, edge, to_m >= from_m)
            }
            s => s,
        })
    }

    /// The first step and its direction (where riders start).
    pub fn start(&self) -> (usize, f64, bool) {
        match self.steps[0] {
            Segment::Edge { edge, from_m, to_m } => (edge, from_m, to_m >= from_m),
            Segment::Turnaround(_) | Segment::Track(_) => unreachable!("checked in new"),
        }
    }

    /// Points (x, z) along the route every `step_m` metres (and at every
    /// step's ends), for re-matching it onto a rebuilt graph or drawing it.
    pub fn points(&self, net: &RoadNetwork, step_m: f64) -> Vec<[f64; 2]> {
        let mut out: Vec<[f64; 2]> = Vec::new();
        for s in &self.steps {
            if let Segment::Track(t) = *s {
                for p in &self.tracks[t as usize].points {
                    let q = [p[0], p[2]];
                    if out
                        .last()
                        .is_none_or(|l| (l[0] - q[0]).hypot(l[1] - q[1]) > 0.01)
                    {
                        out.push(q);
                    }
                }
                continue;
            }
            let Segment::Edge { edge, from_m, to_m } = *s else {
                continue;
            };
            let g = net.geometry(edge);
            let len = (to_m - from_m).abs();
            let n = (len / step_m.max(0.5)).ceil().max(1.0) as usize;
            for k in 0..=n {
                let t = k as f64 / n as f64;
                let p = g.point_at(from_m + (to_m - from_m) * t);
                let q = [p[0], p[2]];
                if out
                    .last()
                    .is_none_or(|l| (l[0] - q[0]).hypot(l[1] - q[1]) > 0.01)
                {
                    out.push(q);
                }
            }
        }
        out
    }

    /// Whether the end joins the start (a loop can be ridden in laps).
    pub fn closes(&self, net: &RoadNetwork) -> bool {
        let first = self.steps[0];
        let last = *self.steps.last().expect("not empty");
        let Segment::Edge {
            edge, from_m, to_m, ..
        } = first
        else {
            return false;
        };
        let start_v = net.start_vertex(edge, to_m >= from_m);
        match last {
            Segment::Edge {
                edge: le,
                from_m: lf,
                to_m: lt,
            } => {
                let len = net.geometry(le).length();
                let at_end = if lt >= lf {
                    lt >= len - JOIN_TOLERANCE_M
                } else {
                    lt <= JOIN_TOLERANCE_M
                };
                at_end && net.end_vertex(le, lt >= lf) == start_v
            }
            Segment::Turnaround(_) | Segment::Track(_) => false,
        }
    }
}

/// Whether edge step `b` starts where edge step `a` ends: at a shared
/// vertex (both at their edge's ends) or at the same point of one edge.
fn joins(net: &RoadNetwork, a: Segment, b: Segment) -> bool {
    let (
        Segment::Edge {
            edge: ea,
            from_m: fa,
            to_m: ta,
        },
        Segment::Edge {
            edge: eb,
            from_m: fb,
            to_m: tb,
        },
    ) = (a, b)
    else {
        return false;
    };
    if ea == eb && (tb >= fb) == (ta >= fa) && (fb - ta).abs() <= JOIN_TOLERANCE_M {
        return true;
    }
    let (la, lb) = (net.geometry(ea).length(), net.geometry(eb).length());
    let a_end = if ta >= fa {
        (ta >= la - JOIN_TOLERANCE_M).then(|| net.edge(ea).to)
    } else {
        (ta <= JOIN_TOLERANCE_M).then(|| net.edge(ea).from)
    };
    let b_start = if tb >= fb {
        (fb <= JOIN_TOLERANCE_M).then(|| net.edge(eb).from)
    } else {
        (fb >= lb - JOIN_TOLERANCE_M).then(|| net.edge(eb).to)
    };
    matches!((a_end, b_start), (Some(x), Some(y)) if x == y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::tests::crossroads;

    fn net() -> RoadNetwork {
        RoadNetwork::new(crossroads())
    }

    /// West arm inwards, then east: 150 m + 200 m.
    fn west_to_east() -> GraphRoute {
        GraphRoute {
            name: "W-E".into(),
            steps: vec![
                RouteStep::Edge {
                    id: EdgeId(1000),
                    from_m: 150.0,
                    to_m: 0.0,
                },
                RouteStep::Edge {
                    id: EdgeId(1001),
                    from_m: 0.0,
                    to_m: 200.0,
                },
            ],
            is_loop: false,
        }
    }

    #[test]
    fn climbing_sums_the_rises_of_the_profile() {
        let mut g = crossroads();
        // The west arm rises 10 m outwards from the centre, so riding it
        // inwards (150 m to 0) descends; the east arm (200 m) rises 6 m,
        // then falls 2 m.
        for e in &mut g.edges {
            let n = (e.length_m() / crate::graph::PROFILE_STEP_M).ceil() as usize + 1;
            e.profile = match e.id.0 {
                1000 => (0..n)
                    .map(|i| 100.0 + 10.0 * i as f64 / (n - 1) as f64)
                    .collect(),
                1001 => (0..n)
                    .map(|i| {
                        let t = i as f64 / (n - 1) as f64;
                        100.0
                            + if t < 0.75 {
                                8.0 * t
                            } else {
                                6.0 - 8.0 * (t - 0.75)
                            }
                    })
                    .collect(),
                _ => Vec::new(),
            };
        }
        let n = RoadNetwork::new(g);
        let plan = west_to_east().resolve(&n).unwrap();
        let gain = plan.elevation_gain_m(&n);
        assert!((gain - 6.0).abs() < 0.2, "{gain}");
        // Without profiles: no climbing known.
        assert_eq!(
            west_to_east()
                .resolve(&net())
                .unwrap()
                .elevation_gain_m(&net()),
            0.0
        );
    }

    #[test]
    fn routes_resolve_by_stable_id() {
        let n = net();
        let plan = west_to_east().resolve(&n).unwrap();
        assert_eq!(plan.steps.len(), 2);
        assert_eq!(plan.length_m(), 350.0);
        assert_eq!(plan.start_of(1), 150.0);
        assert_eq!(plan.start(), (0, 150.0, false));
        assert!(!plan.closes(&n));
        // Back to the stored form.
        assert_eq!(GraphRoute::from_plan(&plan, &n), west_to_east());
    }

    #[test]
    fn broken_routes_are_reported() {
        let n = net();
        let mut r = west_to_east();
        r.steps[1] = RouteStep::Edge {
            id: EdgeId(77),
            from_m: 0.0,
            to_m: 1.0,
        };
        assert_eq!(
            r.resolve(&n),
            Err(RouteBreak::MissingEdge {
                step: 1,
                id: EdgeId(77)
            })
        );
        // East arm ridden inwards does not start at the centre.
        let mut gap = west_to_east();
        gap.steps[1] = RouteStep::Edge {
            id: EdgeId(1001),
            from_m: 200.0,
            to_m: 0.0,
        };
        assert_eq!(gap.resolve(&n), Err(RouteBreak::Gap { step: 1 }));
        assert!(
            RouteBreak::Gap { step: 1 }
                .to_string()
                .contains("does not start")
        );
        let empty = GraphRoute {
            name: "e".into(),
            steps: vec![],
            is_loop: false,
        };
        assert_eq!(empty.resolve(&n), Err(RouteBreak::Empty));
    }

    #[test]
    fn out_and_back_needs_an_explicit_turn() {
        let n = net();
        let out_back = |turn: bool| {
            let mut steps = vec![RouteStep::Edge {
                id: EdgeId(1001),
                from_m: 0.0,
                to_m: 120.0,
            }];
            if turn {
                steps.push(RouteStep::Turnaround);
            }
            steps.push(RouteStep::Edge {
                id: EdgeId(1001),
                from_m: 120.0,
                to_m: 0.0,
            });
            GraphRoute {
                name: "ob".into(),
                steps,
                is_loop: false,
            }
        };
        let plan = out_back(true).resolve(&n).unwrap();
        assert_eq!(plan.length_m(), 240.0);
        assert!(plan.closes(&n), "back at the centre");
        assert_eq!(
            out_back(false).resolve(&n),
            Err(RouteBreak::Gap { step: 1 })
        );
        // A turn followed by another edge is refused.
        let mut bad = out_back(true);
        bad.steps[2] = RouteStep::Edge {
            id: EdgeId(1002),
            from_m: 0.0,
            to_m: 50.0,
        };
        assert_eq!(bad.resolve(&n), Err(RouteBreak::BadTurn { step: 2 }));
    }

    #[test]
    fn text_round_trip() {
        let mut r = west_to_east();
        r.steps.insert(1, RouteStep::Turnaround);
        r.steps.insert(
            2,
            RouteStep::Edge {
                id: EdgeId(1000),
                from_m: 0.0,
                to_m: 10.5,
            },
        );
        r.is_loop = true;
        let text = r.to_text(Some(("Liechtenstein test", 0xabc)));
        assert!(text.contains("package Liechtenstein_test 0000000000000abc"));
        let (back, pkg) = GraphRoute::parse(&text).unwrap();
        assert_eq!(back, r);
        assert_eq!(pkg, Some(("Liechtenstein test".into(), 0xabc)));
        assert!(GraphRoute::parse("ocw-route 1\n").is_err());
        assert!(GraphRoute::parse("ocw-graph-route 1\nname x\n").is_err());
        assert!(GraphRoute::parse("ocw-graph-route 1\nedge 1 2\n").is_err());
        assert!(GraphRoute::parse("ocw-graph-route 1\nfoo\n").is_err());
    }

    fn tp(x: f64, z: f64, y: Option<f64>, surface: Option<Surface>) -> TrackPoint {
        TrackPoint { x, z, y, surface }
    }

    /// Out along the west arm to 100 m, across the field (north-west of
    /// the centre) to the north arm at 150 m, out along it to its end.
    pub(crate) fn across_the_field() -> GraphRoute {
        GraphRoute {
            name: "Field".into(),
            steps: vec![
                RouteStep::Edge {
                    id: EdgeId(1000),
                    from_m: 0.0,
                    to_m: 100.0,
                },
                RouteStep::Track(TrackStep {
                    points: vec![
                        tp(-100.0, -50.0, None, Some(Surface::Grass)),
                        tp(-60.0, -120.0, Some(15.0), Some(Surface::ForestFloor)),
                        tp(-20.0, -150.0, None, None),
                    ],
                    from_edge: Some((EdgeId(1000), 100.0)),
                    to_edge: Some((EdgeId(1002), 150.0)),
                }),
                RouteStep::Edge {
                    id: EdgeId(1002),
                    from_m: 150.0,
                    to_m: 200.0,
                },
            ],
            is_loop: false,
        }
    }

    #[test]
    fn off_road_parts_resolve_between_road_parts() {
        let n = net();
        let r = across_the_field();
        assert!(r.has_tracks() && !west_to_east().has_tracks());
        let plan = r.resolve(&n).unwrap();
        assert_eq!(plan.steps.len(), 3);
        assert_eq!(plan.steps[1], Segment::Track(0));
        let part = plan.track(0).unwrap();
        // From the west arm's point at 100 m to the north arm's at 150 m.
        let (a, b) = (part.points[0], *part.points.last().unwrap());
        assert!((a[0] + 100.0).abs() < 1e-9 && a[2].abs() < 1e-9, "{a:?}");
        assert!(b[0].abs() < 1e-9 && (b[2] + 150.0).abs() < 1e-9, "{b:?}");
        assert_eq!(part.from, (0, 100.0));
        assert_eq!(part.to, (n.edge_index(EdgeId(1002)).unwrap(), 150.0));
        // Smoothed: more points than given, the length about the polyline's.
        assert!(part.points.len() > 5);
        let raw = 50.0 + 40f64.hypot(70.0) + 40f64.hypot(30.0) + 20.0;
        assert!(
            part.length_m < raw && part.length_m > raw - 25.0,
            "{}",
            part.length_m
        );
        assert!((plan.length_m() - (100.0 + part.length_m + 50.0)).abs() < 1e-9);
        assert!((plan.off_road_m() - part.length_m).abs() < 1e-9);
        assert!((plan.start_of(2) - (100.0 + part.length_m)).abs() < 1e-9);
        // Heights: the given one in the middle, the roads' (0) at the ends,
        // linear between; climbing counts the part.
        let top = part.points.iter().map(|p| p[1]).fold(0.0, f64::max);
        assert!(top > 10.0 && top <= 15.0, "{top}");
        assert!(plan.elevation_gain_m(&n) > 10.0);
        // Surfaces from the stored points.
        assert_eq!(part.surface_at(1.0), Surface::Grass);
        assert!((0..200).any(|k| part.surface_at(k as f64) == Surface::ForestFloor));
        // The drawn points go through the field.
        assert!(
            plan.points(&n, 10.0)
                .iter()
                .any(|p| p[0] < -30.0 && p[1] < -60.0)
        );
        // Back to the stored form, unchanged (not the smoothed line).
        assert_eq!(GraphRoute::from_plan(&plan, &n), r);
        assert!(!plan.closes(&n));
    }

    #[test]
    fn off_road_parts_must_join_their_road_parts() {
        let n = net();
        // Not where the next edge step starts.
        let mut r = across_the_field();
        if let RouteStep::Track(t) = &mut r.steps[1] {
            t.to_edge = Some((EdgeId(1002), 120.0));
        }
        assert_eq!(r.resolve(&n), Err(RouteBreak::Track { step: 2 }));
        // Its first point far from where it leaves the road.
        let mut r = across_the_field();
        if let RouteStep::Track(t) = &mut r.steps[1] {
            t.points[0] = tp(-100.0, -190.0, None, None);
            t.points.insert(0, tp(-100.0, -300.0, None, None));
        }
        assert_eq!(r.resolve(&n), Err(RouteBreak::Track { step: 1 }));
        // At the start or the end of a route, or without its anchors.
        let mut r = across_the_field();
        r.steps.remove(0);
        assert_eq!(r.resolve(&n), Err(RouteBreak::Track { step: 0 }));
        let mut r = across_the_field();
        r.steps.pop();
        assert_eq!(r.resolve(&n), Err(RouteBreak::Track { step: 1 }));
        let mut r = across_the_field();
        if let RouteStep::Track(t) = &mut r.steps[1] {
            t.from_edge = None;
        }
        assert_eq!(r.resolve(&n), Err(RouteBreak::Track { step: 1 }));
        // Next to a U-turn.
        let mut r = across_the_field();
        r.steps.insert(1, RouteStep::Turnaround);
        assert!(r.resolve(&n).is_err());
        assert!(
            RouteBreak::Track { step: 1 }
                .to_string()
                .contains("off-road part")
        );
    }

    #[test]
    fn off_road_parts_round_trip_as_text_and_in_packages() {
        let r = across_the_field();
        let text = r.to_text(Some(("Field Land", 7)));
        assert!(
            text.contains("track from 1000 100.00 to 1002 150.00\n"),
            "{text}"
        );
        assert!(text.contains("point -100.00 -50.00 - grass\n"), "{text}");
        assert!(text.contains("point -60.00 -120.00 15.00 forest_floor\n"));
        assert!(text.contains("point -20.00 -150.00\n"));
        let (back, _) = GraphRoute::parse(&text).unwrap();
        assert_eq!(back, r);
        // Errors.
        assert!(GraphRoute::parse("ocw-graph-route 1\npoint 1 2\n").is_err());
        assert!(GraphRoute::parse("ocw-graph-route 1\nedge 1 0 5\ntrack from 1\n").is_err());
        assert!(GraphRoute::parse("ocw-graph-route 1\nedge 1 0 5\ntrack via 1 2\n").is_err());
        assert!(
            GraphRoute::parse("ocw-graph-route 1\nedge 1 0 5\ntrack\npoint 1 2 3 mud\n").is_err()
        );
        // The package's routes section.
        let mut b = Vec::new();
        crate::package::write_routes(std::slice::from_ref(&r), &mut b);
        assert_eq!(crate::package::read_routes(&b).unwrap(), vec![r]);
    }

    /// An off-road part leaving a road cut in a hillside does not start
    /// with a wall: the first step off the road climbs at 20 %, the rest
    /// of the cut fades out, and in the middle it follows the terrain.
    #[test]
    fn off_road_heights_ease_off_the_road_cut() {
        let cum: Vec<f64> = (0..41).map(|i| f64::from(i) * 10.0).collect();
        // The road at 100 m both ends; the meadow beside it 15 m higher.
        let mut ys = vec![115.0; 41];
        ys[0] = 100.0;
        ys[40] = 100.0;
        ease_ends(&mut ys, &cum, TRACK_MAX_GRADE);
        assert_eq!((ys[0], ys[40]), (100.0, 100.0));
        assert!((ys[1] - 102.0).abs() < 1e-9, "{ys:?}");
        for i in 1..41 {
            let g = (ys[i] - ys[i - 1]).abs() / 10.0;
            assert!(g <= 1.75 * TRACK_MAX_GRADE + 1e-9, "{i}: {ys:?}");
        }
        assert_eq!(ys[20], 115.0, "on the meadow in the middle");
        // A gentle start is left alone.
        let mut ys = vec![100.0, 101.0, 103.0, 104.0];
        ease_ends(&mut ys, &[0.0, 10.0, 20.0, 30.0], 0.2);
        assert_eq!(ys, vec![100.0, 101.0, 103.0, 104.0]);
    }

    #[test]
    fn riders_ride_the_off_road_part_like_a_road() {
        use crate::path::{OFF_ROAD_NAME, RidePath};
        use crate::track::Track;
        let n = Arc::new(net());
        let plan = Arc::new(across_the_field().resolve(&n).unwrap());
        let part_len = plan.track(0).unwrap().length_m;
        let mut p = RidePath::on_route(n.clone(), plan.clone(), 0.0, 0);
        // The path grows over the field and on along the north arm without
        // a junction decision.
        p.extend(0.0, &mut |j| j.default);
        let segs = p.segments_from(0);
        assert!(segs.len() >= 3, "{segs:?}");
        assert!(matches!(segs[2], Segment::Edge { from_m, .. } if from_m == 150.0));
        assert_eq!(segs[1], Segment::Track(0));
        assert!(
            p.end_m() >= plan.length_m() - 1.0,
            "{} {}",
            p.end_m(),
            plan.length_m()
        );
        // In the field.
        let mid = 100.0 + part_len / 2.0;
        let q = p.sample(mid).position;
        assert!(q[0] < -20.0 && q[2] < -40.0, "{q:?}");
        assert!(q[1] > 5.0, "climbs to the given height: {q:?}");
        assert_eq!(p.name_at(mid), OFF_ROAD_NAME);
        assert_eq!(p.road_width_at(mid), TRACK_WIDTH_M);
        assert!(matches!(
            p.surface_at(mid),
            Surface::Grass | Surface::ForestFloor
        ));
        assert!(!p.sheltered(mid));
        // It starts where the rounded corner onto it begins (the corner
        // trims up to a few metres of the road before).
        let start = p.off_road_ahead(10.0).unwrap().0;
        assert!((85.0..=100.0).contains(&start), "{start}");
        assert!(p.off_road_at(mid).is_some() && p.off_road_at(50.0).is_none());
        assert!(p.locate(mid).is_none());
        // On the route all the way, the progress counting the part.
        let pr = p.route_progress(mid).unwrap();
        assert!(pr.on_route, "{pr:?}");
        assert!((pr.done_m - mid).abs() < 5.0, "{pr:?}");
        let after = 100.0 + part_len + 20.0;
        let pr = p.route_progress(after).unwrap();
        // The two rounded corners make the path a few metres shorter than
        // the plan's straight joins.
        assert!(pr.on_route && (pr.done_m - after).abs() < 12.0, "{pr:?}");
        assert_ne!(p.name_at(after), OFF_ROAD_NAME);
        // No U-turn in the field.
        let mut q = p.clone();
        assert_eq!(q.u_turn(mid, 3.0), None);
        // A copy from the segments needs the parts (the clients' copies of
        // other riders' paths).
        assert!(RidePath::from_segments(n.clone(), &segs, 0.0, 0).is_err());
        let copy =
            RidePath::from_segments_with(n.clone(), Some(plan.tracks.clone()), &segs, 0.0, 0)
                .unwrap();
        assert_eq!(copy.sample(mid).position, p.sample(mid).position);
    }

    #[test]
    fn off_road_heights_and_surfaces_come_from_the_ground() {
        use crate::ground::{GroundMap, tests::package};
        let ground = GroundMap::from_package(&package(1, |x, _z| 300.0 + x * 0.01));
        let mut t = TrackStep {
            points: vec![
                tp(100.0, 100.0, Some(5.0), None),
                tp(500.0, 300.0, None, None),
                // Outside the world: the GPX height stays.
                tp(90_000.0, 0.0, Some(42.0), None),
            ],
            from_edge: None,
            to_edge: None,
        };
        let mut r = GraphRoute {
            name: "g".into(),
            steps: vec![RouteStep::Track(t.clone())],
            is_loop: false,
        };
        r.fill_tracks_from_ground(&ground);
        t.fill_from_ground(&ground);
        assert_eq!(r.steps[0], RouteStep::Track(t.clone()));
        assert!(
            (t.points[0].y.unwrap() - 301.0).abs() < 0.01,
            "{:?}",
            t.points[0]
        );
        assert!((t.points[1].y.unwrap() - 305.0).abs() < 0.01);
        assert_eq!(t.points[0].surface, Some(Surface::Grass));
        assert_eq!(t.points[2].y, Some(42.0));
        assert_eq!(t.points[2].surface, None);
    }
}
