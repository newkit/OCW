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
//! A route may also **start or end off the road** (2.7 Q1 (b)): a first
//! `track to ID M` (no `from`) starts at the GPX's first point and joins
//! the first edge step; a last `track from ID M` (no `to`) leaves the last
//! edge step and ends in the field. **Trees** near an off-road part are
//! stored with it (`tree X Z R`, found from the world's woods when the
//! route is matched or loaded on a server): when the route is resolved the
//! line is moved around every trunk it would pass through by up to
//! [`TRUNK_BEND_MAX_M`] (2.7 Q2 (c)); a trunk it cannot clear so keeps the
//! GPX line and is listed ([`TrackPart::blocked`]). **The off-road rule**
//! the route was matched with (`offroad MIN AWAY`, 2.7 Q3 (d); written
//! when it is not the default 80 m / 30 m, [`OffRoadRule`]) is kept with
//! it, so a re-match after a rebuild uses the same one.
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

/// Shortest stretch away from the roads (m of GPS track) that becomes an
/// off-road part by default (2.7 Q3).
pub const OFF_ROAD_MIN_M: f64 = 80.0;
/// Distance from every road (m) beyond which a GPS point is off the road
/// by default (2.7 Q3).
pub const OFF_ROAD_AWAY_M: f64 = 30.0;

/// When a stretch of a GPX track away from the roads becomes an off-road
/// part (2.7 Q3 (d)): at least `min_m` metres of GPS track whose points
/// are all more than `away_m` from every road. Chosen in the import
/// dialog (the settings `route.offroad_min_m` / `route.offroad_away_m`)
/// and stored with the route; a route without it was matched with the
/// default 80 m / 30 m.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OffRoadRule {
    pub min_m: f64,
    pub away_m: f64,
}

impl Default for OffRoadRule {
    fn default() -> Self {
        Self {
            min_m: OFF_ROAD_MIN_M,
            away_m: OFF_ROAD_AWAY_M,
        }
    }
}

impl OffRoadRule {
    /// Smallest and largest values the import dialog offers (m).
    pub const MIN_M: (f64, f64) = (20.0, 500.0);
    pub const AWAY_M: (f64, f64) = (10.0, 100.0);

    /// The rule with both values clamped to what the dialog offers.
    pub fn new(min_m: f64, away_m: f64) -> Self {
        Self {
            min_m: min_m.clamp(Self::MIN_M.0, Self::MIN_M.1),
            away_m: away_m.clamp(Self::AWAY_M.0, Self::AWAY_M.1),
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl std::fmt::Display for OffRoadRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "off-road from {:.0} m, {:.0} m from the roads",
            self.min_m, self.away_m
        )
    }
}

/// A tree trunk beside an off-road part, as stored with it: centre (x, z)
/// and radius (m).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StoredTrunk {
    pub x: f64,
    pub z: f64,
    pub r: f64,
}

/// An off-road part of a stored route.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackStep {
    /// The points between the two road parts (the ends on the roads are
    /// added from `from_edge` / `to_edge` when the route is resolved).
    pub points: Vec<TrackPoint>,
    /// Where it leaves the road: the previous edge step's edge and the
    /// metres along it where that step ends. `None`: the part starts the
    /// route at its first point (2.7 Q1 (b)).
    pub from_edge: Option<(EdgeId, f64)>,
    /// Where it joins the road: the next edge step's edge and where that
    /// step starts (`None`: the part ends the route at its last point).
    pub to_edge: Option<(EdgeId, f64)>,
    /// The tree trunks near it ([`TrackStep::find_trunks`]); the resolved
    /// line bends around them (2.7 Q2 (c)).
    pub trunks: Vec<StoredTrunk>,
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

    /// Stores the tree trunks of the network's world near the part
    /// ([`crate::track_trees::trunks_near`]: the woods' trees, the planted
    /// and the mapped ones) – within [`TRUNK_SEARCH_M`] of its stored line
    /// (and the joins to the roads). Leaves the stored ones when the world
    /// has no trees there to look at (no woods, its tiles not loaded).
    pub fn find_trunks(&mut self, net: &RoadNetwork) {
        let mut line: Vec<[f64; 2]> = Vec::new();
        let anchor = |a: Option<(EdgeId, f64)>| {
            let (id, m) = a?;
            let e = net.edge_index(id)?;
            let p = net.geometry(e).point_at(m);
            Some([p[0], p[2]])
        };
        line.extend(anchor(self.from_edge));
        line.extend(self.points.iter().map(|p| [p.x, p.z]));
        line.extend(anchor(self.to_edge));
        if let Some(t) = crate::track_trees::trunks_near(net, &line, TRUNK_SEARCH_M) {
            self.trunks = t;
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
    /// Edge index and metres along it where the part leaves / joins the
    /// roads; `None` at a route's off-road start / end (2.7 Q1 (b)).
    pub from: Option<(usize, f64)>,
    pub to: Option<(usize, f64)>,
    /// Horizontal length (m), as the path measures it.
    pub length_m: f64,
    /// The stored form it was resolved from.
    pub stored: TrackStep,
    /// The trunks the line was moved around, with how far (m, at most
    /// [`TRUNK_BEND_MAX_M`]).
    pub bends: Vec<(StoredTrunk, f64)>,
    /// Trunks the line passes through that a move of
    /// [`TRUNK_BEND_MAX_M`] does not clear: the GPX line is kept there
    /// (listed in the import report), with the move it would need (m).
    pub blocked: Vec<(StoredTrunk, f64)>,
}

/// How far the resolved line may be moved sideways round a trunk (m;
/// 2.7 Q2 (c)).
pub const TRUNK_BEND_MAX_M: f64 = 1.5;
/// Room a rider needs beside a trunk (m, from the riding line to the
/// bark: half a handlebar and a little).
pub const TRUNK_CLEAR_M: f64 = 0.6;
/// How far from an off-road part's stored line trunks are stored (m): the
/// smoothing moves the line a little, the bend at most
/// [`TRUNK_BEND_MAX_M`].
pub const TRUNK_SEARCH_M: f64 = 6.0;

/// Width a rider has on an off-road part (m): a track through the terrain.
pub const TRACK_WIDTH_M: f64 = 3.0;
/// Farthest the first / last point of an off-road part may lie from the
/// road point it leaves / joins (m).
pub const TRACK_JOIN_MAX_M: f64 = 120.0;

impl TrackPart {
    /// The edge the part belongs to (the road it leaves, else the one it
    /// joins): its width and name stand for it in a ride path.
    pub fn edge(&self) -> usize {
        self.from.or(self.to).map_or(0, |a| a.0)
    }

    /// The same part ridden the other way (from its end to its start):
    /// the way back to the road after a finish in the field.
    pub fn reversed(&self) -> Self {
        let n = self.points.len();
        let points: Vec<[f64; 3]> = self.points.iter().rev().copied().collect();
        // `surfaces[k]` holds from point k on: reversed, leg j is the old
        // leg n - 2 - j.
        let surfaces = (0..n)
            .map(|j| {
                self.surfaces
                    .get(n.saturating_sub(2 + j))
                    .or(self.surfaces.first())
                    .copied()
                    .unwrap_or(Surface::Grass)
            })
            .collect();
        Self {
            points,
            surfaces,
            from: self.to,
            to: self.from,
            length_m: self.length_m,
            stored: self.stored.clone(),
            bends: Vec::new(),
            blocked: Vec::new(),
        }
    }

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
    let anchor = |a: Option<(EdgeId, f64)>| -> Result<Option<(usize, f64, [f64; 3])>, RouteBreak> {
        let Some((id, m)) = a else {
            return Ok(None);
        };
        let e = net
            .edge_index(id)
            .ok_or(RouteBreak::MissingEdge { step, id })?;
        let g = net.geometry(e);
        let m = m.clamp(0.0, g.length());
        Ok(Some((e, m, g.point_at(m))))
    };
    let from = anchor(t.from_edge)?;
    let to = anchor(t.to_edge)?;
    // At least one end on the roads, and a line to ride.
    if from.is_none() && to.is_none() {
        return Err(RouteBreak::Track { step });
    }
    let open_ends = usize::from(from.is_none()) + usize::from(to.is_none());
    if t.points.len() < open_ends.max(1) {
        return Err(RouteBreak::Track { step });
    }
    let near = |a: [f64; 3], p: &TrackPoint| (a[0] - p.x).hypot(a[2] - p.z) <= TRACK_JOIN_MAX_M;
    if let (Some(first), Some(last)) = (t.points.first(), t.points.last())
        && (from.is_some_and(|f| !near(f.2, first)) || to.is_some_and(|t| !near(t.2, last)))
    {
        return Err(RouteBreak::Track { step });
    }
    // The road ends, the stored points between (none closer than 0.5 m).
    let mut flat: Vec<([f64; 2], Option<f64>, Surface)> = Vec::new();
    if let Some((_, _, fp)) = from {
        flat.push(([fp[0], fp[2]], Some(fp[1]), Surface::Grass));
    }
    for p in &t.points {
        if let Some(last) = flat.last()
            && (p.x - last.0[0]).hypot(p.z - last.0[1]) < 0.5
        {
            continue;
        }
        flat.push(([p.x, p.z], p.y, p.surface.unwrap_or(Surface::Grass)));
    }
    if let Some((_, _, tp)) = to {
        let last = flat.last().expect("not empty").0;
        if flat.len() > 1 && (tp[0] - last[0]).hypot(tp[2] - last[1]) < 0.5 {
            flat.pop();
        }
        flat.push(([tp[0], tp[2]], Some(tp[1]), Surface::Grass));
    }
    if flat.len() < 2 {
        return Err(RouteBreak::Track { step });
    }
    // The first stretch rides the ground of the first stored point.
    if from.is_some() && flat.len() > 2 {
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
    let raw = ys.clone();
    ease_ends(
        &mut ys,
        &cum,
        TRACK_MAX_GRADE,
        [from.is_some(), to.is_some()],
    );
    let line = |y: &[f64]| -> Vec<([f64; 3], Surface)> {
        flat.iter()
            .zip(y)
            .map(|(p, &y)| ([p.0[0], y, p.0[1]], p.2))
            .collect()
    };
    let pts = smooth(line(&ys), 2);
    let (pts, bends, blocked) = bend_round_trunks(pts, &t.trunks);
    // On the drawn ground (the network's, where it covers the part): the
    // line every [`DRAPE_STEP_M`] at the terrain's height plus its height
    // over the ground at the joins and in the ease towards the roads (the
    // same line with that as its height, so it runs through the same
    // points). The points are added on the line's
    // legs: its horizontal length – the path's distances – stays as
    // without the ground.
    let pts = match net.ground() {
        Some(ground) => {
            // The height over the ground: the road's at the joins, the
            // ease after them, nothing elsewhere.
            let last = flat.len() - 1;
            let ease: Vec<f64> = flat
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let joins = (i == 0 && from.is_some()) || (i == last && to.is_some());
                    let road = ground
                        .height(p.0[0], p.0[1])
                        .filter(|_| joins)
                        .map_or(0.0, |h| raw[i] - h);
                    ys[i] - raw[i] + road
                })
                .collect();
            let (eased, _, _) = bend_round_trunks(smooth(line(&ease), 2), &t.trunks);
            drape(&pts, &eased, ground)
        }
        None => pts,
    };
    let points: Vec<[f64; 3]> = pts.iter().map(|p| p.0).collect();
    let surfaces = pts.iter().map(|p| p.1).collect();
    let length_m = horizontal_len(&points);
    Ok(TrackPart {
        points,
        surfaces,
        from: from.map(|(e, m, _)| (e, m)),
        to: to.map(|(e, m, _)| (e, m)),
        length_m,
        stored: t.clone(),
        bends,
        blocked,
    })
}

/// Spacing (m) of an off-road part's points on the drawn ground: the
/// terrain is a 5 m grid of triangles (10 m in older grids), so a line of
/// 1 m chords lies within a few centimetres of it.
pub const DRAPE_STEP_M: f64 = 1.0;

/// The line `pts` laid on `ground`: every leg cut into chords of at most
/// [`DRAPE_STEP_M`], each point at the ground's height plus the ease of
/// `eased` (the same line with the ease towards the roads as its height;
/// interpolated along each leg). Points off the ground keep the line's
/// height.
fn drape(
    pts: &[([f64; 3], Surface)],
    eased: &[([f64; 3], Surface)],
    ground: &crate::ground::GroundMap,
) -> Vec<([f64; 3], Surface)> {
    if pts.len() < 2 || eased.len() != pts.len() {
        return pts.to_vec();
    }
    let mut out = Vec::with_capacity(pts.len() * 4);
    for (i, w) in pts.windows(2).enumerate() {
        let (a, b) = (w[0].0, w[1].0);
        let (ea, eb) = (eased[i].0[1], eased[i + 1].0[1]);
        let n = ((b[0] - a[0]).hypot(b[2] - a[2]) / DRAPE_STEP_M)
            .ceil()
            .max(1.0) as usize;
        for k in 0..n {
            let t = k as f64 / n as f64;
            let (x, z) = (a[0] + (b[0] - a[0]) * t, a[2] + (b[2] - a[2]) * t);
            let y = match ground.height(x, z) {
                Some(h) => h + ea + (eb - ea) * t,
                None => a[1] + (b[1] - a[1]) * t,
            };
            out.push(([x, y, z], w[0].1));
        }
    }
    let (last, s) = pts[pts.len() - 1];
    let e = eased[eased.len() - 1].0[1];
    let y = ground.height(last[0], last[2]).map_or(last[1], |h| h + e);
    out.push(([last[0], y, last[2]], s));
    out
}

/// Distance (m) from `c` to the polyline `pts` (x, z of the points) and
/// the index of the nearest leg.
fn line_distance(pts: &[([f64; 3], Surface)], c: [f64; 2]) -> (f64, usize) {
    let mut best = (f64::INFINITY, 0);
    for (i, w) in pts.windows(2).enumerate() {
        let (a, b) = ([w[0].0[0], w[0].0[2]], [w[1].0[0], w[1].0[2]]);
        let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
        let l2 = dx * dx + dz * dz;
        let t = if l2 > 0.0 {
            (((c[0] - a[0]) * dx + (c[1] - a[1]) * dz) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let d = (c[0] - a[0] - t * dx).hypot(c[1] - a[1] - t * dz);
        if d < best.0 {
            best = (d, i);
        }
    }
    best
}

/// Resamples a polyline to legs of at most `step` metres (heights and
/// surfaces carried along).
fn densify(pts: Vec<([f64; 3], Surface)>, step: f64) -> Vec<([f64; 3], Surface)> {
    let mut out = Vec::with_capacity(pts.len() * 2);
    for w in pts.windows(2) {
        let (a, b) = (w[0].0, w[1].0);
        let n = ((b[0] - a[0]).hypot(b[2] - a[2]) / step).ceil().max(1.0) as usize;
        for k in 0..n {
            let t = k as f64 / n as f64;
            out.push((std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t), w[0].1));
        }
    }
    if let Some(l) = pts.last() {
        out.push(*l);
    }
    out
}

/// Moves the line `pts` (smoothed) sideways around every trunk of
/// `trunks` it passes through – where the riding line comes closer than
/// the trunk's radius plus [`TRUNK_CLEAR_M`] – by the least move that
/// clears it, at most [`TRUNK_BEND_MAX_M`], away from the trunk (to the
/// other side when that one hits another trunk), faded in and out along
/// the line (2.7 Q2 (c)). The ends (on the roads, or a route's start and
/// finish) never move. Returns the line, the bends and the trunks that
/// cannot be cleared (the line is left as it was there).
#[allow(clippy::type_complexity)]
fn bend_round_trunks(
    pts: Vec<([f64; 3], Surface)>,
    trunks: &[StoredTrunk],
) -> (
    Vec<([f64; 3], Surface)>,
    Vec<(StoredTrunk, f64)>,
    Vec<(StoredTrunk, f64)>,
) {
    let hits = |pts: &[([f64; 3], Surface)], t: &StoredTrunk| {
        line_distance(pts, [t.x, t.z]).0 < t.r + TRUNK_CLEAR_M - 1e-6
    };
    if pts.len() < 2 || !trunks.iter().any(|t| hits(&pts, t)) {
        return (pts, Vec::new(), Vec::new());
    }
    let orig = pts.clone();
    let mut pts = densify(pts, 0.5);
    let n = pts.len();
    let cum: Vec<f64> = {
        let mut c = vec![0.0];
        for w in pts.windows(2) {
            let d = (w[1].0[0] - w[0].0[0]).hypot(w[1].0[2] - w[0].0[2]);
            c.push(c.last().expect("not empty") + d);
        }
        c
    };
    let len = cum[n - 1];
    // Unit normals (to the right of the riding direction) at each point.
    let normal = |pts: &[([f64; 3], Surface)], i: usize| -> [f64; 2] {
        let (a, b) = (pts[i.saturating_sub(1)].0, pts[(i + 1).min(n - 1)].0);
        let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
        let l = dx.hypot(dz).max(1e-9);
        [-dz / l, dx / l]
    };
    let mut order: Vec<&StoredTrunk> = trunks.iter().collect();
    order.sort_by(|a, b| {
        let ka = line_distance(&pts, [a.x, a.z]).1;
        let kb = line_distance(&pts, [b.x, b.z]).1;
        ka.cmp(&kb)
    });
    let (mut bends, mut blocked) = (Vec::new(), Vec::new());
    for t in order {
        if !hits(&pts, t) {
            continue;
        }
        // A move must not run into a trunk the line clears now.
        let clear_now: Vec<&StoredTrunk> = trunks.iter().filter(|k| !hits(&pts, k)).collect();
        let (d, k) = line_distance(&pts, [t.x, t.z]);
        let need = t.r + TRUNK_CLEAR_M;
        // The side of the line the trunk is on (+1: right).
        let nrm = normal(&pts, k);
        let p = pts[k].0;
        let side = ((t.x - p[0]) * nrm[0] + (t.z - p[2]) * nrm[1]).signum();
        let side = if side == 0.0 { 1.0 } else { side };
        // Away from it (need − d), or past it on the other side (need + d).
        let mut best: Option<(Vec<([f64; 3], Surface)>, f64)> = None;
        // (A few centimetres more: the normals of a bent line are not
        // exact.)
        for (amount, dir) in [(need - d, -side), (need + d, side)] {
            if amount > TRUNK_BEND_MAX_M + 1e-9 {
                continue;
            }
            let amount = (amount + 0.05).min(TRUNK_BEND_MAX_M);
            // Full move within the trunk's reach along the line, faded out
            // over a ramp on both sides (a smooth S a rider can follow).
            let at = cum[k];
            let hold = need + 0.5;
            let ramp = (6.0 * amount).max(5.0);
            // A trunk at a fixed end (the road, the start) cannot be passed.
            if at < 1.0 || at > len - 1.0 {
                continue;
            }
            let mut cand = pts.clone();
            for i in 1..n - 1 {
                let s = (cum[i] - at).abs();
                let w = if s <= hold {
                    1.0
                } else if s < hold + ramp {
                    let u = (s - hold) / ramp;
                    0.5 * (1.0 + (std::f64::consts::PI * u).cos())
                } else {
                    0.0
                };
                // The ends never move: the move fades out over the last 2 m.
                let w = w * (cum[i].min(len - cum[i]) / 2.0).min(1.0);
                if w == 0.0 {
                    continue;
                }
                let nm = normal(&pts, i);
                cand[i].0[0] += dir * amount * w * nm[0];
                cand[i].0[2] += dir * amount * w * nm[1];
            }
            let clear = !hits(&cand, t) && !clear_now.iter().any(|c| hits(&cand, c));
            if clear && best.as_ref().is_none_or(|b| amount < b.1) {
                best = Some((cand, amount));
            }
        }
        match best {
            Some((cand, amount)) => {
                pts = cand;
                bends.push((*t, amount));
            }
            None => blocked.push((*t, need - d)),
        }
    }
    if bends.is_empty() {
        // Nothing moved: the line as it was.
        return (orig, bends, blocked);
    }
    (pts, bends, blocked)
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
fn ease_ends(ys: &mut [f64], cum: &[f64], grade: f64, on_road: [bool; 2]) {
    let n = ys.len();
    if n < 3 {
        return;
    }
    let len = cum[n - 1];
    let fixed = ys.to_vec();
    for start in [true, false] {
        // A route's off-road start or finish is on the terrain itself.
        if !on_road[usize::from(!start)] {
            continue;
        }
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
    /// The rule its off-road parts were matched with (2.7 Q3 (d)).
    pub off_road: OffRoadRule,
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
        let mut plan = RoutePlan::with_tracks(net, self.name.clone(), steps, tracks, self.is_loop)?;
        plan.off_road = self.off_road;
        Ok(plan)
    }

    /// Whether the route has off-road parts (older apps cannot ride it).
    pub fn has_tracks(&self) -> bool {
        self.steps.iter().any(|s| matches!(s, RouteStep::Track(_)))
    }

    /// Stores the tree trunks near every off-road part
    /// ([`TrackStep::find_trunks`]).
    pub fn find_trunks(&mut self, net: &RoadNetwork) {
        for s in &mut self.steps {
            if let RouteStep::Track(t) = s {
                t.find_trunks(net);
            }
        }
    }

    /// The box (x, z) around each off-road part's points and the road
    /// points it joins.
    pub fn track_boxes(&self, net: &RoadNetwork) -> Vec<([f64; 2], [f64; 2])> {
        let anchor = |a: Option<(EdgeId, f64)>| {
            let (id, m) = a?;
            let e = net.edge_index(id)?;
            let p = net.geometry(e).point_at(m);
            Some([p[0], p[2]])
        };
        let mut out = Vec::new();
        for s in &self.steps {
            if let RouteStep::Track(t) = s {
                let mut b: Option<([f64; 2], [f64; 2])> = None;
                let pts = t
                    .points
                    .iter()
                    .map(|p| [p.x, p.z])
                    .chain(anchor(t.from_edge))
                    .chain(anchor(t.to_edge));
                for p in pts {
                    let (lo, hi) = b.get_or_insert((p, p));
                    *lo = [lo[0].min(p[0]), lo[1].min(p[1])];
                    *hi = [hi[0].max(p[0]), hi[1].max(p[1])];
                }
                out.extend(b);
            }
        }
        out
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
            off_road: plan.off_road,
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
        // Only when not the default: older apps refuse the line.
        if !self.off_road.is_default() {
            s.push_str(&format!(
                "offroad {:.1} {:.1}\n",
                self.off_road.min_m, self.off_road.away_m
            ));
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
                    for t in &t.trunks {
                        s.push_str(&format!("tree {:.2} {:.2} {:.3}\n", t.x, t.z, t.r));
                    }
                }
            }
        }
        s
    }

    /// Parses the text form; returns the route and the package line (name,
    /// fingerprint) if present.
    pub fn parse(text: &str) -> Result<(Self, Option<(String, u64)>), String> {
        // `#` starts a comment, except on the `name` line: a route's name
        // is what a person gave it ("A & B #2", an uploaded GPX's title)
        // and is written as it is (`to_text`).
        let mut lines = text
            .lines()
            .map(|l| {
                let t = l.trim();
                if t.starts_with("name ") {
                    t
                } else {
                    l.split('#').next().unwrap_or("").trim()
                }
            })
            .filter(|l| !l.is_empty());
        if lines.next() != Some("ocw-graph-route 1") {
            return Err("not an ocw-graph-route 1 file".into());
        }
        let mut route = GraphRoute {
            name: String::new(),
            steps: Vec::new(),
            is_loop: false,
            off_road: OffRoadRule::default(),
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
                "offroad" => {
                    let v: Vec<f64> = rest
                        .split_whitespace()
                        .map(|t| t.parse::<f64>().map_err(|e| format!("{t}: {e}")))
                        .collect::<Result<_, _>>()?;
                    let [min_m, away_m] = v[..] else {
                        return Err(format!("expected `offroad MIN AWAY`: {line}"));
                    };
                    route.off_road = OffRoadRule::new(min_m, away_m);
                }
                "tree" => {
                    let Some(RouteStep::Track(t)) = route.steps.last_mut() else {
                        return Err(format!("a tree outside a track: {line}"));
                    };
                    let v: Vec<f64> = rest
                        .split_whitespace()
                        .map(|t| t.parse::<f64>().map_err(|e| format!("{t}: {e}")))
                        .collect::<Result<_, _>>()?;
                    let [x, z, r] = v[..] else {
                        return Err(format!("expected `tree X Z R`: {line}"));
                    };
                    t.trunks.push(StoredTrunk { x, z, r });
                }
                "turn" => route.steps.push(RouteStep::Turnaround),
                "track" => {
                    let v: Vec<&str> = rest.split_whitespace().collect();
                    let mut t = TrackStep {
                        points: Vec::new(),
                        from_edge: None,
                        to_edge: None,
                        trunks: Vec::new(),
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
    /// The off-road parts ([`Segment::Track`] indexes them): the route's
    /// own, then – for a route that ends in the field – the last one
    /// reversed, the way back to the road after the finish
    /// ([`RoutePlan::return_track`]).
    pub tracks: Arc<Vec<TrackPart>>,
    /// The rule its off-road parts were matched with.
    pub off_road: OffRoadRule,
    /// How many of `tracks` are the route's own.
    route_tracks: usize,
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
        mut steps: Vec<Segment>,
        tracks: Vec<TrackPart>,
        is_loop: bool,
    ) -> Result<Self, RouteBreak> {
        if !steps.iter().any(|s| matches!(s, Segment::Edge { .. })) {
            return Err(RouteBreak::Empty);
        }
        if let Segment::Turnaround(_) = steps[0] {
            return Err(RouteBreak::BadTurn { step: 0 });
        }
        let part = |i: u32| tracks.get(i as usize);
        // An off-road part's open end (no road) only at the route's start
        // or finish (2.7 Q1 (b)); a loop has none.
        let last = steps.len() - 1;
        for (i, s) in steps.iter().enumerate() {
            if let Segment::Track(t) = *s {
                let ok = part(t).is_some_and(|p| {
                    p.from.is_none() == (i == 0 && !is_loop)
                        && p.to.is_none() == (i == last && !is_loop)
                });
                if !ok {
                    return Err(RouteBreak::Track { step: i });
                }
            }
        }
        for i in 1..steps.len() {
            let ok = match (steps[i - 1], steps[i]) {
                (Segment::Edge { edge, to_m, .. }, Segment::Track(t)) => part(t)
                    .and_then(|p| p.from)
                    .is_some_and(|f| f.0 == edge && (f.1 - to_m).abs() <= JOIN_TOLERANCE_M),
                (Segment::Track(t), Segment::Edge { edge, from_m, .. }) => part(t)
                    .and_then(|p| p.to)
                    .is_some_and(|f| f.0 == edge && (f.1 - from_m).abs() <= JOIN_TOLERANCE_M),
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
                (Segment::Edge { .. }, Segment::Edge { .. }) => {
                    join_edges(net, &mut steps[i - 1..=i])
                }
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
        // On later laps the first road starts at its vertex (see `step`).
        // Join the last road to it without moving the first lap's start.
        if is_loop && let Some(s) = closing_edge(net, &steps) {
            steps[last] = s;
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
        // The way back from a finish in the field.
        let route_tracks = tracks.len();
        let mut tracks = tracks;
        if let Some(Segment::Track(t)) = steps.last() {
            let back = tracks[*t as usize].reversed();
            tracks.push(back);
        }
        Ok(Self {
            name: name.into(),
            steps,
            is_loop,
            tracks: Arc::new(tracks),
            off_road: OffRoadRule::default(),
            route_tracks,
            starts_m,
            length_m: at,
        })
    }

    /// The route's own off-road parts (without the way back of
    /// [`Self::return_track`]).
    pub fn route_tracks(&self) -> &[TrackPart] {
        &self.tracks[..self.route_tracks]
    }

    /// For a route that ends in the field (2.7 Q1 (b)): the index of the
    /// part that rides its last off-road part back to the road, which the
    /// path takes after the finish and a U-turn.
    pub fn return_track(&self) -> Option<u32> {
        (self.tracks.len() > self.route_tracks).then_some(self.route_tracks as u32)
    }

    /// Whether the route starts off the road (on the terrain at the GPX's
    /// first point, 2.7 Q1 (b)).
    pub fn starts_off_road(&self) -> bool {
        matches!(self.steps[0], Segment::Track(_))
    }

    /// Whether the route ends off the road (its finish in the field).
    pub fn ends_off_road(&self) -> bool {
        matches!(self.steps.last(), Some(Segment::Track(_)))
    }

    /// Where riders start (x, y, z): the first step's first point.
    pub fn start_point(&self, net: &RoadNetwork) -> [f64; 3] {
        match self.steps[0] {
            Segment::Track(t) => self.tracks[t as usize].points[0],
            Segment::Edge { edge, from_m, .. } => net.geometry(edge).point_at(from_m),
            Segment::Turnaround(_) => unreachable!("checked in new"),
        }
    }

    /// The road's width where riders start (m): an off-road start is a
    /// track ([`TRACK_WIDTH_M`]).
    pub fn start_width_m(&self, net: &RoadNetwork) -> f64 {
        match self.steps[0] {
            Segment::Track(_) => TRACK_WIDTH_M,
            _ => net.edge(self.start().0).width_m,
        }
    }

    /// Length of one lap (metres).
    pub fn length_m(&self) -> f64 {
        self.length_m
    }

    /// The plan with its off-road parts' heights and surfaces taken from
    /// the network's ground ([`TrackStep::fill_from_ground`]: the world's
    /// terrain and land cover where it covers them, else the stored – GPX
    /// – heights), and the tree trunks near them from its woods
    /// ([`TrackStep::find_trunks`], the line bends round them); unchanged
    /// without off-road parts.
    pub fn with_ground(self, net: &RoadNetwork) -> Self {
        if self.tracks.is_empty() || (net.ground().is_none() && net.woods().is_none()) {
            return self;
        }
        let mut r = GraphRoute::from_plan(&self, net);
        // A lean world (spec 4.7.4 *The server's lean world load*): the
        // tiles under the off-road parts first.
        if let Some(feed) = net.tile_feed() {
            let reach = TRUNK_SEARCH_M + crate::woods::MAX_TRUNK_RADIUS_M;
            for (lo, hi) in r.track_boxes(net) {
                feed.cover(
                    [lo[0] - reach, lo[1] - reach],
                    [hi[0] + reach, hi[1] + reach],
                );
            }
        }
        if let Some(ground) = net.ground() {
            r.fill_tracks_from_ground(ground);
        }
        r.find_trunks(net);
        r.resolve(net).unwrap_or(self)
    }

    /// The off-road part of [`Segment::Track`]`(i)`.
    pub fn track(&self, i: u32) -> Option<&TrackPart> {
        self.tracks.get(i as usize)
    }

    /// Length of the off-road parts of one lap (m).
    pub fn off_road_m(&self) -> f64 {
        self.route_tracks().iter().map(|t| t.length_m).sum()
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

    /// The first edge step and its direction: where riders start – or,
    /// on a route that starts off the road, where it reaches the roads
    /// (bots start there; the riders on the terrain, [`Self::start_point`]).
    pub fn start(&self) -> (usize, f64, bool) {
        self.steps
            .iter()
            .find_map(|s| match *s {
                Segment::Edge { edge, from_m, to_m } => Some((edge, from_m, to_m >= from_m)),
                _ => None,
            })
            .expect("checked in new: a route has an edge step")
    }

    /// Points (x, z) along the route every `step_m` metres (and at every
    /// step's ends), for re-matching it onto a rebuilt graph or drawing it.
    pub fn points(&self, net: &RoadNetwork, step_m: f64) -> Vec<[f64; 2]> {
        self.points_marked(net, step_m)
            .into_iter()
            .map(|(p, _)| p)
            .collect()
    }

    /// [`Self::points`], each with whether it belongs to an off-road part
    /// (a `track` step; spec 2.7 *GPX routes for hosted rides*: the
    /// preview map draws those in another colour). A point where a road
    /// step meets an off-road part counts as the road's.
    pub fn points_marked(&self, net: &RoadNetwork, step_m: f64) -> Vec<([f64; 2], bool)> {
        let mut out: Vec<([f64; 2], bool)> = Vec::new();
        for s in &self.steps {
            if let Segment::Track(t) = *s {
                for p in &self.tracks[t as usize].points {
                    let q = [p[0], p[2]];
                    if out
                        .last()
                        .is_none_or(|(l, _)| (l[0] - q[0]).hypot(l[1] - q[1]) > 0.01)
                    {
                        out.push((q, true));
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
                    .is_none_or(|(l, _)| (l[0] - q[0]).hypot(l[1] - q[1]) > 0.01)
                {
                    out.push((q, false));
                }
            }
        }
        out
    }

    /// Whether the end joins the start (a loop can be ridden in laps).
    pub fn closes(&self, net: &RoadNetwork) -> bool {
        closing_edge(net, &self.steps).is_some()
    }
}

/// Exact offset if the step reaches the vertex in this direction.
fn vertex_offset(net: &RoadNetwork, edge: usize, forward: bool, at: f64) -> Option<f64> {
    if forward {
        let len = net.geometry(edge).length();
        (at >= len - JOIN_TOLERANCE_M).then_some(len)
    } else {
        (at <= JOIN_TOLERANCE_M).then_some(0.0)
    }
}

/// The last road joined to the first vertex. Even when both are the
/// same edge, the next lap starts at its vertex, never at a split.
fn closing_edge(net: &RoadNetwork, steps: &[Segment]) -> Option<Segment> {
    let Segment::Edge { edge, from_m, to_m } = *steps.first()? else {
        return None;
    };
    let start = net.start_vertex(edge, to_m >= from_m);
    let mut last = *steps.last()?;
    let Segment::Edge { edge, from_m, to_m } = &mut last else {
        return None;
    };
    let forward = *to_m >= *from_m;
    if net.end_vertex(*edge, forward) != start {
        return None;
    }
    *to_m = vertex_offset(net, *edge, forward, *to_m)?;
    Some(last)
}

/// Join two roads at their shared vertex, or accept a split on one edge.
/// A stored distance can fall just short of the end (centimetres in a
/// route file, even a few bits after a grid cut). Use the exact offsets
/// for a vertex join so `RidePath::end_vertex` can follow the next road.
fn join_edges(net: &RoadNetwork, pair: &mut [Segment]) -> bool {
    let [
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
    ] = pair
    else {
        return false;
    };
    let (a_forward, b_forward) = (*ta >= *fa, *tb >= *fb);
    if ea == eb && a_forward == b_forward && (*fb - *ta).abs() <= JOIN_TOLERANCE_M {
        return true;
    }
    if net.end_vertex(*ea, a_forward) != net.start_vertex(*eb, b_forward) {
        return false;
    }
    let (Some(end), Some(start)) = (
        vertex_offset(net, *ea, a_forward, *ta),
        vertex_offset(net, *eb, !b_forward, *fb),
    ) else {
        return false;
    };
    *ta = end;
    *fb = start;
    true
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
            off_road: Default::default(),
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

    /// Two roads meet at their `to` ends. The stored edge length can be a
    /// few bits short after a grid cut (Masca) or rounded to centimetres in
    /// a route file. Both steps must meet exactly on the rider's path.
    #[test]
    fn a_rounded_join_carries_the_rider_onto_the_next_road() {
        use crate::graph::RoadClass;
        use crate::junction::fixtures::{Road, graph};
        use crate::{RidePath, Track};

        let length = 84.213_101_239_833_29;
        let v = [[0.0, 0.0], [length, 0.0], [2.0 * length, 0.0]];
        let road = |a| Road::straight(&v, a, 1, RoadClass::Secondary, 4.0, |_| 0.0);
        let n = Arc::new(RoadNetwork::new(graph(&v, vec![road(0), road(2)])));
        let mut r = west_to_east();
        r.steps = vec![
            RouteStep::Edge {
                id: EdgeId(1),
                from_m: 0.12,
                to_m: n.geometry(0).length().next_down(),
            },
            RouteStep::Edge {
                id: EdgeId(2),
                from_m: n.geometry(1).length().next_down(),
                to_m: 0.18,
            },
        ];
        let (file, _) = GraphRoute::parse(&r.to_text(None)).unwrap();
        for route in [r, file] {
            let plan = Arc::new(route.resolve(&n).unwrap());
            let mut path = RidePath::on_route(n.clone(), plan.clone(), 0.0, 0);
            path.extend(85.0, &mut |j| j.default);
            assert!(path.end_m() > 100.0, "stopped at {}", path.end_m());
            assert_eq!(path.locate(100.0).unwrap().0, 1);
            assert!(path.route_progress(100.0).unwrap().on_route);
            assert!((path.sample(100.0).position[0] - 100.12).abs() < 1e-8);
            assert!((plan.start_of(1) - (length - 0.12)).abs() < 1e-8);
            assert!((plan.length_m() - (2.0 * length - 0.30)).abs() < 1e-8);
        }
    }

    #[test]
    fn a_rounded_loop_end_meets_the_first_road_on_the_next_lap() {
        use crate::RidePath;
        use crate::graph::RoadClass;
        use crate::junction::fixtures::{Road, graph};

        let v = [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let roads = (0..4)
            .map(|i| Road::straight(&v, i, (i + 1) % 4, RoadClass::Secondary, 4.0, |_| 0.0))
            .collect();
        let n = Arc::new(RoadNetwork::new(graph(&v, roads)));
        let mut steps: Vec<_> = (0..4).map(|i| Segment::whole(&n, i, true)).collect();
        if let Segment::Edge { from_m, .. } = &mut steps[0] {
            *from_m = 10.0;
        }
        if let Segment::Edge { to_m, .. } = &mut steps[3] {
            *to_m = 99.997;
        }
        let plan = Arc::new(RoutePlan::new(&n, "loop", steps, true).unwrap());
        assert!(plan.closes(&n));
        assert_eq!(plan.start(), (0, 10.0, true));
        let mut path = RidePath::on_route(n, plan, 0.0, 0);
        for d in 0..=425 {
            path.extend(f64::from(d), &mut |j| j.default);
        }
        assert_eq!(path.route_progress(425.0).unwrap().lap, 1);
        assert_eq!(path.locate(425.0).unwrap().0, 0);
    }

    #[test]
    fn a_short_self_loop_closes_at_the_vertex_even_inside_the_split_tolerance() {
        use crate::graph::RoadClass;
        use crate::junction::fixtures::{Road, graph};

        let v = [[0.0, 0.0]];
        let mut road = Road::straight(&v, 0, 0, RoadClass::Path, 1.0, |_| 0.0);
        road.points = vec![v[0], [0.1, 0.0], [0.1, 0.1], [0.0, 0.1], v[0]];
        let n = RoadNetwork::new(graph(&v, vec![road]));
        let leg = |to_m| Segment::Edge {
            edge: 0,
            from_m: 0.1,
            to_m,
        };
        let plan = RoutePlan::new(&n, "loop", vec![leg(0.398)], true).unwrap();
        assert!(plan.closes(&n));
        assert_eq!(plan.steps, [leg(n.geometry(0).length())]);
    }

    #[test]
    fn a_rounded_join_still_requires_both_offsets_within_tolerance() {
        let n = net();
        let plan = |end, start| {
            let mut r = west_to_east();
            if let RouteStep::Edge { to_m, .. } = &mut r.steps[0] {
                *to_m = end;
            }
            if let RouteStep::Edge { from_m, .. } = &mut r.steps[1] {
                *from_m = start;
            }
            r.resolve(&n)
        };
        assert_eq!(plan(0.5, 0.5), west_to_east().resolve(&n));
        for r in [plan(0.501, 0.0), plan(0.0, 0.501)] {
            assert_eq!(r, Err(RouteBreak::Gap { step: 1 }));
        }
    }

    #[test]
    fn a_split_or_turn_near_a_vertex_keeps_its_own_offset() {
        let n = net();
        let leg = |from_m, to_m| Segment::Edge {
            edge: 0,
            from_m,
            to_m,
        };
        for steps in [
            vec![leg(100.0, 0.3), leg(0.3, 0.1)],
            vec![
                leg(100.0, 0.3),
                Segment::Turnaround(TurnReason::Manual),
                leg(0.3, 100.0),
            ],
        ] {
            let plan = RoutePlan::new(&n, "partial", steps.clone(), false).unwrap();
            assert_eq!(plan.steps, steps);
        }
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
            off_road: Default::default(),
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
                off_road: Default::default(),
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
        // A name with `#` (an uploaded GPX's title) keeps it; comments on
        // other lines are still comments.
        let mut named = west_to_east();
        named.name = "A & B #2 + 50% – Ü".into();
        let (back, _) = GraphRoute::parse(&named.to_text(None)).unwrap();
        assert_eq!(back.name, named.name);
        let commented: String = named
            .to_text(None)
            .lines()
            .map(|l| match l.starts_with("edge ") {
                true => format!("{l} # a comment\n"),
                false => format!("{l}\n"),
            })
            .collect();
        assert!(commented.contains("# a comment"));
        assert_eq!(GraphRoute::parse(&commented).unwrap().0, back);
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
                    trunks: Vec::new(),
                }),
                RouteStep::Edge {
                    id: EdgeId(1002),
                    from_m: 150.0,
                    to_m: 200.0,
                },
            ],
            is_loop: false,
            off_road: Default::default(),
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
        assert_eq!(part.from, Some((0, 100.0)));
        assert_eq!(part.to, Some((n.edge_index(EdgeId(1002)).unwrap(), 150.0)));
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
        ease_ends(&mut ys, &cum, TRACK_MAX_GRADE, [true, true]);
        assert_eq!((ys[0], ys[40]), (100.0, 100.0));
        assert!((ys[1] - 102.0).abs() < 1e-9, "{ys:?}");
        for i in 1..41 {
            let g = (ys[i] - ys[i - 1]).abs() / 10.0;
            assert!(g <= 1.75 * TRACK_MAX_GRADE + 1e-9, "{i}: {ys:?}");
        }
        assert_eq!(ys[20], 115.0, "on the meadow in the middle");
        // A gentle start is left alone.
        let mut ys = vec![100.0, 101.0, 103.0, 104.0];
        ease_ends(&mut ys, &[0.0, 10.0, 20.0, 30.0], 0.2, [true, true]);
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

    /// The field route with trunks at a point of its resolved line:
    /// `offset` m to the right of it, radius `r`.
    fn with_trunk(offset: f64, r: f64) -> (GraphRoute, StoredTrunk, Vec<[f64; 3]>) {
        let n = net();
        let mut route = across_the_field();
        let line = route.resolve(&n).unwrap().track(0).unwrap().points.clone();
        let k = line.len() / 2;
        let (a, b) = (line[k - 1], line[k + 1]);
        let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
        let l = dx.hypot(dz);
        let t = StoredTrunk {
            x: line[k][0] - dz / l * offset,
            z: line[k][2] + dx / l * offset,
            r,
        };
        if let RouteStep::Track(s) = &mut route.steps[1] {
            s.trunks.push(t);
        }
        (route, t, line)
    }

    /// Smallest distance (m) from (x, z) to a polyline of (x, y, z).
    fn gap(line: &[[f64; 3]], c: [f64; 2]) -> f64 {
        let pts: Vec<([f64; 3], Surface)> = line.iter().map(|p| (*p, Surface::Grass)).collect();
        line_distance(&pts, c).0
    }

    /// A trunk on the line of an off-road part (2.7 Q2 (c)): the resolved
    /// line bends round it by at most 1.5 m and clears it by the rider's
    /// room; a rider following the route passes it; the text keeps it.
    #[test]
    fn the_off_road_line_bends_round_a_trunk_by_at_most_1_5_m() {
        let n = Arc::new(net());
        for offset in [0.0, 0.3, -0.5] {
            let (route, t, before) = with_trunk(offset, 0.35);
            let plan = Arc::new(route.resolve(&n).unwrap());
            let part = plan.track(0).unwrap();
            assert_eq!(part.bends.len(), 1, "{offset}");
            assert!(part.blocked.is_empty());
            let moved = part.bends[0].1;
            assert!(moved > 0.0 && moved <= TRUNK_BEND_MAX_M, "{moved}");
            // Clears the trunk by its radius and the rider's room.
            let g = gap(&part.points, [t.x, t.z]);
            assert!(g >= t.r + TRUNK_CLEAR_M - 1e-6, "{offset}: {g}");
            // No point of the line moved more than 1.5 m from the GPX line.
            for p in &part.points {
                assert!(
                    gap(&before, [p[0], p[2]]) <= TRUNK_BEND_MAX_M + 1e-6,
                    "{p:?}"
                );
            }
            // The ends on the roads stay.
            assert_eq!(part.points[0], before[0]);
            assert_eq!(part.points.last(), before.last());
            // The rider's path passes it.
            let mut p = crate::path::RidePath::on_route(n.clone(), plan.clone(), 0.0, 0);
            p.extend(0.0, &mut |j| j.default);
            use crate::track::Track;
            let closest = (0..4000)
                .map(|i| {
                    let q = p.sample(f64::from(i) * 0.1).position;
                    (q[0] - t.x).hypot(q[2] - t.z)
                })
                .fold(f64::INFINITY, f64::min);
            assert!(closest >= t.r + TRUNK_CLEAR_M - 0.05, "{offset}: {closest}");
            // Round trip: every rider resolves the same bend.
            let text = route.to_text(None);
            assert!(text.contains("tree "), "{text}");
            let (back, _) = GraphRoute::parse(&text).unwrap();
            assert_eq!(back.resolve(&n).unwrap().track(0).unwrap().bends.len(), 1);
            let mut b = Vec::new();
            crate::package::write_routes(std::slice::from_ref(&route), &mut b);
            assert_eq!(
                crate::package::read_routes(&b).unwrap(),
                vec![route.clone()]
            );
        }
        // A trunk beside the line is left alone.
        let (route, _, before) = with_trunk(2.5, 0.3);
        let part = route.resolve(&n).unwrap().track(0).unwrap().clone();
        assert!(part.bends.is_empty() && part.blocked.is_empty());
        assert_eq!(part.points, before);
    }

    /// A trunk too thick to pass within 1.5 m (an old oak right on the
    /// GPX line): the line stays the GPX's and the trunk is listed for
    /// the import report.
    #[test]
    fn a_trunk_the_bend_cannot_clear_keeps_the_line_and_is_reported() {
        let n = net();
        let (route, t, before) = with_trunk(0.0, 1.0);
        let plan = route.resolve(&n).unwrap();
        let part = plan.track(0).unwrap();
        assert!(part.bends.is_empty());
        assert_eq!(part.blocked.len(), 1);
        assert_eq!(part.blocked[0].0, t);
        assert!(part.blocked[0].1 > TRUNK_BEND_MAX_M, "{:?}", part.blocked);
        assert_eq!(part.points, before, "the GPX line is kept");
        let report = crate::matching::MatchReport {
            plan: plan.clone(),
            off_road: Vec::new(),
            points: 10,
            used: 10,
            uturns: 0,
            gps_length_m: plan.length_m(),
            against_oneway_m: 0.0,
        };
        let s = report.summary();
        assert!(s.contains("stands on the line"), "{s}");
        assert!(s.contains("the GPX line is kept"), "{s}");
    }

    /// Route texts and packages from before the off-road rule resolve
    /// with the default 80 m / 30 m.
    #[test]
    fn old_route_texts_are_read_with_the_default_off_road_rule() {
        let text = "ocw-graph-route 1\nname Old\nedge 1000 0.00 100.00\n";
        let (r, _) = GraphRoute::parse(text).unwrap();
        assert_eq!(r.off_road, OffRoadRule::default());
        assert_eq!(r.resolve(&net()).unwrap().off_road, OffRoadRule::default());
        assert_eq!(
            crate::matching::MatchParams::default()
                .with_rule(r.off_road)
                .rule(),
            OffRoadRule::new(80.0, 30.0)
        );
        // The default is not written (older apps read the file).
        assert!(!r.to_text(None).contains("offroad"));
        let mut b = Vec::new();
        crate::package::write_routes(std::slice::from_ref(&r), &mut b);
        assert_eq!(
            crate::package::read_routes(&b).unwrap()[0].off_road,
            OffRoadRule::default()
        );
        // Another rule round-trips as text and in the package.
        let mut custom = r.clone();
        custom.off_road = OffRoadRule::new(120.0, 40.0);
        let text = custom.to_text(None);
        assert!(text.contains("offroad 120.0 40.0\n"), "{text}");
        assert_eq!(GraphRoute::parse(&text).unwrap().0, custom);
        let mut b = Vec::new();
        crate::package::write_routes(std::slice::from_ref(&custom), &mut b);
        assert_eq!(crate::package::read_routes(&b).unwrap(), vec![custom]);
        assert!(GraphRoute::parse("ocw-graph-route 1\noffroad 80\nedge 1 0 5\n").is_err());
    }

    /// A route that starts and ends off the road resolves: the first part
    /// from the GPX's first point to the road, the last from the road to
    /// its last point; riders start on the first and turn after the last.
    /// Ground over the crossroads (four 1 km tiles round the centre, a
    /// 10 m grid): bumps of a few metres every 20 – 30 m.
    fn bumpy_ground() -> Arc<crate::ground::GroundMap> {
        let h = |x: f64, z: f64| 1.2 * (x / 9.0).sin() + 0.8 * (z / 7.0).cos();
        let mut pkg = crate::ground::tests::package(1, h);
        pkg.tiles.clear();
        for (tx, tz) in [(-1, -1), (0, -1), (-1, 0), (0, 0)] {
            let key = crate::package::TileKey { x: tx, z: tz };
            let o = key.origin(1000.0);
            let mut heights = Vec::new();
            for k in 0..101 {
                for i in 0..101 {
                    heights.push(h(o[0] + f64::from(i) * 10.0, o[1] + f64::from(k) * 10.0) as f32);
                }
            }
            pkg.tiles.insert(
                key,
                crate::package::Tile {
                    key,
                    heights,
                    roads: Vec::new(),
                },
            );
        }
        Arc::new(crate::ground::GroundMap::from_package(&pkg))
    }

    /// The car-park start's video (2026-12-13): the rider rides on the
    /// drawn ground along an off-road part, also between GPX points 20 m
    /// apart on bumpy ground – before, the line ran straight from point
    /// to point, through the bumps and over the hollows by up to a metre.
    #[test]
    fn the_rider_rides_on_the_drawn_ground_along_an_off_road_part() {
        use crate::path::RidePath;
        use crate::track::Track;
        let ground = bumpy_ground();
        let n = Arc::new(net().with_ground(Some(ground.clone())));
        let points: Vec<TrackPoint> = (0..6)
            .map(|i| {
                let f = f64::from(i);
                tp(
                    -160.0 + 10.0 * f + 3.0 * (f * 1.3).sin(),
                    -120.0 + 18.0 * f,
                    None,
                    None,
                )
            })
            .collect();
        let r = GraphRoute {
            name: "Bumpy car park".into(),
            steps: vec![
                RouteStep::Track(TrackStep {
                    points,
                    from_edge: None,
                    to_edge: Some((EdgeId(1000), 100.0)),
                    trunks: Vec::new(),
                }),
                RouteStep::Edge {
                    id: EdgeId(1000),
                    from_m: 100.0,
                    to_m: 0.0,
                },
            ],
            is_loop: false,
            off_road: Default::default(),
        };
        let plan = Arc::new(r.resolve(&n).unwrap().with_ground(&n));
        let part = &plan.tracks[0];
        let p = RidePath::on_route(n.clone(), plan.clone(), 0.0, 0);
        // Along the part but for its last 45 m: the ease down to the road,
        // which lies 2 m under this ground (no road cut drawn here).
        let mut d = 0.0;
        let mut worst: (f64, f64) = (0.0, 0.0);
        while d < part.length_m - 45.0 {
            let q = p.sample(d).position;
            let h = ground.height(q[0], q[2]).unwrap();
            if (q[1] - h).abs() > worst.0.abs() {
                worst = (q[1] - h, d);
            }
            d += 0.25;
        }
        let pw = part
            .points
            .iter()
            .map(|q| q[1] - ground.height(q[0], q[2]).unwrap())
            .fold(0.0f64, |a, b| if b.abs() > a.abs() { b } else { a });
        assert!(
            worst.0.abs() < 0.05,
            "the wheels {:+.3} m off the ground at {:.2} m of {:.1} (points {pw:+.3}, {} of them)",
            worst.0,
            worst.1,
            part.length_m,
            part.points.len()
        );
        // And it ends on the road, at the road's height.
        let end = *part.points.last().unwrap();
        let road = n.geometry(0).point_at(100.0);
        assert!((end[1] - road[1]).abs() < 1e-6, "{end:?} vs {road:?}");
        // Without the ground (a network without it) the same line, the same
        // length: the riders' distances agree.
        let bare = GraphRoute::from_plan(&plan, &n)
            .resolve(&Arc::new(net()))
            .unwrap();
        assert!((bare.tracks[0].length_m - part.length_m).abs() < 1e-9);
    }

    #[test]
    fn a_route_may_start_and_end_off_the_road() {
        use crate::path::RidePath;
        use crate::track::Track;
        let n = Arc::new(net());
        let tp2 = |x: f64, z: f64| tp(x, z, None, None);
        let r = GraphRoute {
            name: "Car park".into(),
            steps: vec![
                RouteStep::Track(TrackStep {
                    points: vec![tp2(-150.0, -90.0), tp2(-120.0, -40.0)],
                    from_edge: None,
                    to_edge: Some((EdgeId(1000), 100.0)),
                    trunks: Vec::new(),
                }),
                RouteStep::Edge {
                    id: EdgeId(1000),
                    from_m: 100.0,
                    to_m: 0.0,
                },
                RouteStep::Edge {
                    id: EdgeId(1001),
                    from_m: 0.0,
                    to_m: 120.0,
                },
                RouteStep::Track(TrackStep {
                    points: vec![tp2(140.0, 40.0), tp2(160.0, 90.0)],
                    from_edge: Some((EdgeId(1001), 120.0)),
                    to_edge: None,
                    trunks: Vec::new(),
                }),
            ],
            is_loop: false,
            off_road: Default::default(),
        };
        let plan = Arc::new(r.resolve(&n).unwrap());
        assert!(plan.starts_off_road() && plan.ends_off_road());
        assert_eq!(plan.start_point(&n), [-150.0, 0.0, -90.0]);
        assert_eq!(plan.start(), (0, 100.0, false), "the first road step");
        let (first, last) = (&plan.tracks[0], &plan.tracks[1]);
        assert_eq!((first.from, first.to), (None, Some((0, 100.0))));
        assert_eq!((last.from, last.to), (Some((1, 120.0)), None));
        assert_eq!(*last.points.last().unwrap(), [160.0, 0.0, 90.0]);
        // The way back after the finish: the last part reversed.
        assert_eq!(plan.return_track(), Some(2));
        assert_eq!(plan.tracks[2].points[0], [160.0, 0.0, 90.0]);
        assert!((plan.off_road_m() - first.length_m - last.length_m).abs() < 1e-9);
        assert_eq!(GraphRoute::from_plan(&plan, &n), r);
        // Ridden: the path starts on the terrain and runs on to the finish
        // and back.
        let mut p = RidePath::on_route(n.clone(), plan.clone(), 0.0, 0);
        assert_eq!(p.segments_from(0)[0], Segment::Track(0));
        assert!(p.route_progress(1.0).unwrap().on_route);
        let q = p.sample(0.0).position;
        assert!(
            (q[0] + 150.0).abs() < 1e-6 && (q[2] + 90.0).abs() < 1e-6,
            "{q:?}"
        );
        for _ in 0..20 {
            let end = p.end_m();
            p.extend(end, &mut |j| j.default);
        }
        let segs = p.segments_from(0);
        assert!(segs.contains(&Segment::Track(1)), "{segs:?}");
        let k = segs.iter().position(|s| *s == Segment::Track(1)).unwrap();
        assert!(matches!(segs[k + 1], Segment::Turnaround(_)), "{segs:?}");
        assert_eq!(segs[k + 2], Segment::Track(2));
        assert!(
            matches!(segs[k + 3], Segment::Edge { edge: 1, from_m, to_m } if from_m == 120.0 && to_m == 0.0),
            "{segs:?}"
        );
        let finish = (0..20000)
            .map(|i| f64::from(i) * 0.5)
            .find(|&d| p.route_progress(d).is_some_and(|r| r.finished))
            .expect("finished");
        let at = p.sample(finish).position;
        assert!(
            (at[0] - 160.0).abs() < 3.0 && (at[2] - 90.0).abs() < 3.0,
            "{at:?}"
        );
        // Errors: an open end in the middle, both ends open, a loop.
        let mut bad = r.clone();
        bad.steps.swap(0, 1);
        assert!(bad.resolve(&n).is_err());
        let mut bad = r.clone();
        if let RouteStep::Track(t) = &mut bad.steps[0] {
            t.to_edge = None;
        }
        assert!(bad.resolve(&n).is_err());
        let mut bad = r.clone();
        bad.is_loop = true;
        assert!(bad.resolve(&n).is_err());
        // As text.
        let text = r.to_text(None);
        assert!(text.contains("track to 1000 100.00\n"), "{text}");
        assert!(text.contains("track from 1001 120.00\n"), "{text}");
        assert_eq!(GraphRoute::parse(&text).unwrap().0, r);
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
            trunks: Vec::new(),
        };
        let mut r = GraphRoute {
            name: "g".into(),
            steps: vec![RouteStep::Track(t.clone())],
            is_loop: false,
            off_road: Default::default(),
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
