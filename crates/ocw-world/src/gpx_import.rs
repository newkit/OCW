//! GPX routes for hosted rides, the shared core (spec 2.7 *GPX routes for
//! hosted rides*, decisions G1 – G6): what every app does with a GPX file
//! before and after it is matched onto a world's roads. Pure and
//! wasm-safe – the desktop, the browser and the server call the same code;
//! fetching the graph blocks a track crosses on a streamed grid is
//! `ocw_worldstore::stream::grid::gpx`.
//!
//! 1. **Prepared** ([`prepare`]): parsed, **stripped** to the track
//!    geometry (G3 (a): times, heart rate, extensions, waypoints and names
//!    other than the track's are dropped – [`Prepared::kept_gpx`] is what
//!    is kept beside the route, G6) and held to the **limits** (G4: at
//!    most [`MAX_LENGTH_M`]; more than [`MAX_POINTS`] points are thinned
//!    with Douglas – Peucker within [`THIN_MAX_TOLERANCE_M`], else
//!    refused).
//! 2. **Cut at the edge of the built world** ([`coverage_cut`], spec 4.7.5
//!    W3 (a), E5 – it replaced 2.7 G2's cut at the world's edge): the
//!    track is matched where it lies in the built world (the world's
//!    [`crate::coverage::Coverage`]); before it enters and after it leaves
//!    is cut, and a gap between two parts inside is ridden on the built
//!    roads that join its sides – else the route ends there. The report
//!    says where, and the preview map shows the parts not ridden.
//! 3. **Trimmed near home** ([`trim_near_home`], G3): an end that lies on
//!    a residential street (`highway=residential` / `living_street` /
//!    `service`, or in a residential area where the caller knows land use)
//!    loses up to [`HOME_TRIM_M`]; an option, on by default.
//! 4. **Matched** ([`import_on_network`]) with the off-road parts as track
//!    steps (G1 (b): the route text with its `track` steps is what a hosted
//!    ride shares), reported ([`GpxImport::summary`]) with the preview
//!    polyline.
//! 5. **Kept for rematching** (G6 (a), [`RouteOrigin`]): the route text
//!    names the kept GPX, the world, its version and graph fingerprint in
//!    comment lines (older apps read the route unchanged); when the world
//!    has a new version ([`RouteOrigin::needs_rematch`]) the route is
//!    matched again from the kept GPX.

use crate::geo::Projection;
use crate::gpx::{Gpx, GpxPoint, haversine_m};
use crate::graph::RoadClass;
use crate::graph_route::{GraphRoute, OffRoadRule};
use crate::matching::{MatchParams, RouteMatch, match_gpx_report_with};
use crate::network::RoadNetwork;
use crate::places::Place;

/// The longest GPX imported (m, G4).
pub const MAX_LENGTH_M: f64 = 300_000.0;
/// The most track points matched (G4); more are thinned first.
pub const MAX_POINTS: usize = 50_000;
/// The thinning's tolerances, tried in turn (m): the largest still keeps
/// the track's shape (within GPS noise and under the matcher's own 10 m
/// resampling).
pub const THIN_TOLERANCES_M: [f64; 4] = [1.0, 2.0, 3.5, 5.0];
/// The largest tolerance of [`THIN_TOLERANCES_M`] (m).
pub const THIN_MAX_TOLERANCE_M: f64 = 5.0;
/// How much of an end near home is trimmed (m, G3).
pub const HOME_TRIM_M: f64 = 500.0;
/// An end lies on a street when the street is this near (m).
pub const HOME_ROAD_M: f64 = 30.0;
/// At most this share of the track is trimmed at one end.
pub const HOME_TRIM_MAX_SHARE: f64 = 1.0 / 3.0;
/// The corridor around the track whose graph blocks are fetched (m).
pub const CORRIDOR_M: f64 = 200.0;

/// The choices of an import (the dialog's, `ride.import-gpx`'s).
#[derive(Debug, Clone, PartialEq)]
pub struct ImportOptions {
    /// The route's name (the user edits the track's name); `None`: the
    /// GPX track's name, else "GPX route".
    pub name: Option<String>,
    /// The off-road rule (spec 2.7 Q3 (d)).
    pub rule: OffRoadRule,
    /// Trim the ends near home (G3; on by default).
    pub trim_near_home: bool,
    /// What a track that leaves the built world and comes back rides
    /// (spec 4.7.5 Q5 (c): the host is asked; ride on by default).
    pub gap: GapChoice,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            name: None,
            rule: OffRoadRule::default(),
            trim_near_home: true,
            gap: GapChoice::default(),
        }
    }
}

/// What the host chose for a GPX that leaves the built world and comes
/// back (spec 4.7.5 Q5, decided (c): the host is asked, with the three
/// ways the question named). Without a gap the choice changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GapChoice {
    /// (a) Ride on after a gap over the built roads that join its two
    /// sides (where none do, the route ends there) – the behaviour before
    /// the ask, and where the host's row starts.
    #[default]
    RideOn,
    /// (b) End the route where the track first leaves the built world.
    EndAtGap,
    /// (c) Ride one part of the track inside the built world only (0: the
    /// first; a number past the last part rides the last).
    Part(usize),
}

impl GapChoice {
    /// The word of the console lines and the route file (`ride-on`,
    /// `end`, `part 2` – parts counted from 1).
    pub fn word(self) -> String {
        match self {
            Self::RideOn => "ride-on".into(),
            Self::EndAtGap => "end".into(),
            Self::Part(k) => format!("part {}", k + 1),
        }
    }

    /// [`Self::word`] back (`part N` also as `partN` / `N`).
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        match s {
            "ride-on" | "on" | "a" => return Some(Self::RideOn),
            "end" | "b" => return Some(Self::EndAtGap),
            _ => {}
        }
        let n = s.strip_prefix("part").unwrap_or(s).trim();
        let n: usize = n.parse().ok()?;
        (n >= 1).then(|| Self::Part(n - 1))
    }

    /// Every choice for a track of `parts` parts inside the built world,
    /// in the row's order: ride on, end at the gap, part 1, part 2, …
    /// (none without a gap).
    pub fn all(parts: usize) -> Vec<Self> {
        if parts < 2 {
            return Vec::new();
        }
        let mut v = vec![Self::RideOn, Self::EndAtGap];
        v.extend((0..parts).map(Self::Part));
        v
    }

    /// The next (`forward`) or previous choice among [`Self::all`],
    /// wrapping round.
    pub fn step(self, parts: usize, forward: bool) -> Self {
        let all = Self::all(parts);
        let Some(i) = all.iter().position(|c| *c == self) else {
            return all.first().copied().unwrap_or_default();
        };
        let n = all.len();
        all[if forward {
            (i + 1) % n
        } else {
            (i + n - 1) % n
        }]
    }

    /// The row's value ("ride on", "end at the gap", "part 2 of 3").
    pub fn label(self, parts: usize) -> String {
        match self {
            Self::RideOn => "ride on".into(),
            Self::EndAtGap => "end at the gap".into(),
            Self::Part(k) => format!("part {} of {parts}", k.min(parts.saturating_sub(1)) + 1),
        }
    }
}

/// How a GPX with too many points was thinned (G4).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thinned {
    pub from: usize,
    pub to: usize,
    /// The Douglas – Peucker tolerance used (m).
    pub tolerance_m: f64,
}

/// A GPX read for import: stripped, within the limits.
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    /// The route's name.
    pub name: String,
    /// The points to match (thinned when there were too many).
    pub gpx: Gpx,
    /// The stripped GPX kept beside the route (G6): the track geometry
    /// (latitude, longitude, elevation) under its name, every point of it.
    pub kept_gpx: String,
    pub thinned: Option<Thinned>,
}

/// Parses `gpx_text`, strips it to the track (G3) and holds it to the
/// limits (G4). Errors: not GPX, too long, too many points to thin.
pub fn prepare(gpx_text: &str, opts: &ImportOptions) -> Result<Prepared, String> {
    let mut gpx = Gpx::parse(gpx_text).map_err(|e| format!("not a GPX file: {e}"))?;
    if gpx.points.len() < 2 {
        return Err("the GPX has fewer than two track points".into());
    }
    let name = opts
        .name
        .clone()
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        // The track's own name (G3: not the file's metadata or author).
        .or_else(|| gpx.segments.iter().find_map(|s| s.name.clone()))
        .or_else(|| gpx.name.clone())
        .unwrap_or_else(|| "GPX route".into());
    let len = gpx.length_m();
    if len > MAX_LENGTH_M {
        return Err(format!(
            "this GPX is {:.0} km long: at most {:.0} km can be imported (split it into stages)",
            len / 1000.0,
            MAX_LENGTH_M / 1000.0
        ));
    }
    let kept_gpx = Gpx::to_text(&name, &gpx.points);
    let thinned = if gpx.points.len() > MAX_POINTS {
        let from = gpx.points.len();
        let mut done = None;
        // The largest tolerance first: when even it keeps too many, the
        // track is refused without trying the finer ones.
        let coarsest = thin(&gpx.points, THIN_MAX_TOLERANCE_M).len();
        let tries = if coarsest > MAX_POINTS {
            &[][..]
        } else {
            &THIN_TOLERANCES_M[..]
        };
        for &tol in tries {
            let keep = thin(&gpx.points, tol);
            if keep.len() <= MAX_POINTS {
                done = Some((keep, tol));
                break;
            }
        }
        let Some((keep, tol)) = done else {
            return Err(format!(
                "this GPX has {from} points: thinned within {THIN_MAX_TOLERANCE_M:.0} m (its shape kept) it still has {coarsest}, more than {MAX_POINTS}"
            ));
        };
        gpx.points = keep;
        gpx.segments.clear();
        Some(Thinned {
            from,
            to: gpx.points.len(),
            tolerance_m: tol,
        })
    } else {
        None
    };
    gpx.name = Some(name.clone());
    Ok(Prepared {
        name,
        gpx,
        kept_gpx,
        thinned,
    })
}

/// Douglas – Peucker thinning of `points` within `tol_m` (in a local
/// projection around the first point); the ends are always kept.
pub fn thin(points: &[GpxPoint], tol_m: f64) -> Vec<GpxPoint> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let proj = Projection::local(points[0].lat, points[0].lon);
    let xy: Vec<[f64; 2]> = points.iter().map(|p| proj.project(p.lat, p.lon)).collect();
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0usize, points.len() - 1)];
    let tol2 = tol_m * tol_m;
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (mut far, mut at) = (0.0, a);
        for (i, p) in xy.iter().enumerate().take(b).skip(a + 1) {
            let d = seg_d2(*p, xy[a], xy[b]);
            if d > far {
                far = d;
                at = i;
            }
        }
        if far > tol2 {
            keep[at] = true;
            stack.push((a, at));
            stack.push((at, b));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(p, k)| k.then_some(*p))
        .collect()
}

fn seg_d2(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let len2 = ab[0] * ab[0] + ab[1] * ab[1];
    let t = if len2 > 0.0 {
        (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a[0] + ab[0] * t - p[0]).powi(2) + (a[1] + ab[1] * t - p[1]).powi(2)
}

/// Gaps outside the built world shorter than this (m along the GPX) are
/// ridden as part of the track (a corner of an unbuilt tile).
pub const MIN_GAP_M: f64 = 100.0;

/// A stretch of the track outside the built world between two kept parts
/// (spec 4.7.5 W3 (a), E5).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CoverageGap {
    /// Along the GPX, where it leaves and where it comes back (m).
    pub leaves_at_m: f64,
    pub enters_at_m: f64,
    /// Where it leaves / comes back (latitude, longitude).
    pub leaves: (f64, f64),
    pub enters: (f64, f64),
    /// The place nearest to them ("Vaduz"; coordinates without places).
    pub leaves_near: String,
    pub enters_near: String,
    /// The GPX points of the gap with the last point before it and the
    /// first after it (latitude, longitude): the preview map's gap.
    pub points: Vec<(f64, f64)>,
    /// The route rides on after it: the built roads join where the track
    /// leaves and where it comes back. Else the route ends where it leaves
    /// and the rest of the track is refused.
    pub bridged: bool,
}

impl CoverageGap {
    /// Its length along the GPX (m).
    pub fn length_m(&self) -> f64 {
        self.enters_at_m - self.leaves_at_m
    }
}

/// A part of the track inside the built world (between gaps; spec 4.7.5
/// Q5 (c): the host may ride one of them).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CoveragePart {
    /// Along the GPX, where it starts and ends (m).
    pub from_m: f64,
    pub to_m: f64,
    /// The place nearest to its ends.
    pub from_near: String,
    pub to_near: String,
}

impl CoveragePart {
    /// "0 – 12 km".
    pub fn span(&self) -> String {
        format!("{} – {}", km_short(self.from_m), km(self.to_m))
    }
}

/// Where a track was cut at the edge of the built world (spec 4.7.5
/// W3 (a), E5; replaces 2.7 G2's cut at the world's edge).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CoverageCut {
    /// The track before it enters the built world (m; 0: it starts inside).
    pub start_cut_m: f64,
    /// The track after it last leaves it (m; 0: it ends inside), or after
    /// a gap that is not bridged.
    pub end_cut_m: f64,
    /// Along the GPX, where the kept part starts and ends (m).
    pub enters_at_m: f64,
    pub leaves_at_m: f64,
    /// Where it enters / leaves (latitude, longitude).
    pub enters: (f64, f64),
    pub leaves: (f64, f64),
    /// The place nearest to them ("Vaduz"; coordinates without places).
    pub enters_near: String,
    pub leaves_near: String,
    /// The stretches outside between kept parts, in order.
    pub gaps: Vec<CoverageGap>,
    /// The GPX points cut before the start and after the end, each with
    /// the kept point next to it (latitude, longitude; the map).
    pub start_points: Vec<(f64, f64)>,
    pub end_points: Vec<(f64, f64)>,
    /// The track's parts inside the built world, in order (all of them,
    /// whatever was chosen; two or more: the host is asked, Q5 (c)).
    pub parts: Vec<CoveragePart>,
    /// What the host chose for the gaps ([`GapChoice`]; ride on when the
    /// track has no gap).
    pub choice: GapChoice,
}

impl CoverageCut {
    /// Whether anything was cut.
    pub fn cut(&self) -> bool {
        self.start_cut_m > 0.0 || self.end_cut_m > 0.0 || !self.gaps.is_empty()
    }

    /// The report's lines ("leaves the built world after 41 km near Vaduz;
    /// the last 23 km are not built yet").
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let GapChoice::Part(k) = self.choice {
            let n = self.parts.len();
            let mut l = format!(
                "part {} of {n} in the built world chosen: from {} near {} to {} near {}",
                k + 1,
                km(self.enters_at_m),
                self.enters_near,
                km(self.leaves_at_m),
                self.leaves_near
            );
            let parts: Vec<String> = [("first", self.start_cut_m), ("last", self.end_cut_m)]
                .into_iter()
                .filter(|(_, m)| *m > 0.0)
                .map(|(w, m)| format!("the {w} {}", km(m)))
                .collect();
            if !parts.is_empty() {
                l.push_str(&format!("; {} are not ridden", parts.join(" and ")));
            }
            out.push(l);
            return out;
        }
        let ends_at_gap = self.gaps.last().is_some_and(|g| !g.bridged);
        // Both ends outside and nothing between: one line (the menu's
        // page has room for about two).
        if self.start_cut_m > 0.0 && self.end_cut_m > 0.0 && self.gaps.is_empty() {
            out.push(format!(
                "built from {} near {} to {} near {}; the first {} and the last {} are not built yet",
                km(self.start_cut_m),
                self.enters_near,
                km(self.leaves_at_m),
                self.leaves_near,
                km(self.start_cut_m),
                km(self.end_cut_m)
            ));
            return out;
        }
        if self.start_cut_m > 0.0 {
            out.push(format!(
                "enters the built world after {} near {}; the first {} are not built yet",
                km(self.start_cut_m),
                self.enters_near,
                km(self.start_cut_m)
            ));
        }
        for g in &self.gaps {
            out.push(if g.bridged {
                format!(
                    "leaves the built world after {} near {} and comes back after {} near {}: \
                     the {} between are not built yet and ridden on the built roads",
                    km(g.leaves_at_m),
                    g.leaves_near,
                    km(g.enters_at_m),
                    g.enters_near,
                    km(g.length_m())
                )
            } else if self.choice == GapChoice::EndAtGap {
                format!(
                    "leaves the built world after {} near {} and comes back after {} near {}: \
                     as chosen, the route ends there and the last {} are cut",
                    km(g.leaves_at_m),
                    g.leaves_near,
                    km(g.enters_at_m),
                    g.enters_near,
                    km(self.end_cut_m)
                )
            } else {
                format!(
                    "leaves the built world after {} near {} and comes back after {} near {}, \
                     but no built road joins the two: the route ends there and the last {} are cut",
                    km(g.leaves_at_m),
                    g.leaves_near,
                    km(g.enters_at_m),
                    g.enters_near,
                    km(self.end_cut_m)
                )
            });
        }
        if self.end_cut_m > 0.0 && !ends_at_gap {
            out.push(format!(
                "leaves the built world after {} near {}; the last {} are not built yet",
                km(self.leaves_at_m),
                self.leaves_near,
                km(self.end_cut_m)
            ));
        }
        out
    }

    /// The parts of the GPX not ridden (latitude, longitude): before the
    /// start, the gaps, after the end – the preview map draws them dimmed.
    pub fn outside(&self) -> Vec<Vec<(f64, f64)>> {
        let mut out = Vec::new();
        for p in [&self.start_points, &self.end_points] {
            if p.len() >= 2 {
                out.push(p.clone());
            }
        }
        out.extend(
            self.gaps
                .iter()
                .filter(|g| g.bridged && g.points.len() >= 2)
                .map(|g| g.points.clone()),
        );
        out
    }
}

/// "41 km", "1.2 km", "350 m".
fn km(m: f64) -> String {
    if m >= 10_000.0 {
        format!("{:.0} km", m / 1000.0)
    } else if m >= 1000.0 {
        format!("{:.1} km", m / 1000.0)
    } else {
        format!("{m:.0} m")
    }
}

/// The start of a span in km without the unit ("0", "1.8", "130").
fn km_short(m: f64) -> String {
    if m < 50.0 {
        "0".into()
    } else if m >= 10_000.0 {
        format!("{:.0}", m / 1000.0)
    } else {
        format!("{:.1}", m / 1000.0)
    }
}

/// "47.150 N, 9.520 E".
fn coords((lat, lon): (f64, f64)) -> String {
    format!(
        "{:.3} {}, {:.3} {}",
        lat.abs(),
        if lat >= 0.0 { "N" } else { "S" },
        lon.abs(),
        if lon >= 0.0 { "E" } else { "W" }
    )
}

/// The edge of the built world (spec 4.7.5 W3 (a), E5; it replaces 2.7
/// G2's `world_edge_cut`, which cut at the world's edge): the parts of
/// `points` that lie in the built world (`inside`, from the world's
/// [`crate::coverage::Coverage`]) as ranges of points, in order, and
/// where the track was cut – before it first enters, after it last
/// leaves and the gaps between (stretches outside shorter than
/// [`MIN_GAP_M`] are kept in the track). The import matches the parts
/// together: where the built roads join a gap's two sides the route rides
/// on after it ("resumes where it re-enters"), else it ends at the gap.
/// `None` when no two points lie inside (the GPX is refused).
pub fn coverage_cut(
    points: &[GpxPoint],
    inside: &dyn Fn(f64, f64) -> bool,
) -> Option<(Vec<std::ops::Range<usize>>, CoverageCut)> {
    cut_with(points, inside, None)
}

/// [`coverage_cut`] where the built world ends at its roads: the land
/// built around a region's roads (the margin tiles: terrain, no roads)
/// counts as outside where the track comes from or goes to outside – an
/// end of a part next to a gap loses its points with no road within
/// [`ROAD_NEAR_M`] (`near_road`). The import's cut ([`import_on_network`]).
pub fn coverage_cut_on_roads(
    points: &[GpxPoint],
    inside: &dyn Fn(f64, f64) -> bool,
    near_road: &dyn Fn(f64, f64) -> bool,
) -> Option<(Vec<std::ops::Range<usize>>, CoverageCut)> {
    cut_with(points, inside, Some(near_road))
}

/// A point is on the built roads when one lies within this (m: the
/// matcher's search radius).
pub const ROAD_NEAR_M: f64 = 50.0;

fn cut_with(
    points: &[GpxPoint],
    inside: &dyn Fn(f64, f64) -> bool,
    near_road: Option<&dyn Fn(f64, f64) -> bool>,
) -> Option<(Vec<std::ops::Range<usize>>, CoverageCut)> {
    let mut along = vec![0.0; points.len()];
    for i in 1..points.len() {
        let (a, b) = (&points[i - 1], &points[i]);
        along[i] = along[i - 1] + haversine_m(a.lat, a.lon, b.lat, b.lon);
    }
    // Runs of points inside.
    let is_in: Vec<bool> = points.iter().map(|p| inside(p.lat, p.lon)).collect();
    let mut runs: Vec<std::ops::Range<usize>> = Vec::new();
    let mut i = 0;
    while i < points.len() {
        if !is_in[i] {
            i += 1;
            continue;
        }
        let start = i;
        while i < points.len() && is_in[i] {
            i += 1;
        }
        // A short stretch outside joins the run before it.
        match runs.last_mut() {
            Some(r) if along[start] - along[r.end - 1] < MIN_GAP_M => r.end = i,
            _ => runs.push(start..i),
        }
    }
    // The margin's land without roads next to a gap or an end outside.
    if let Some(road) = near_road {
        let on = |i: usize| road(points[i].lat, points[i].lon);
        for r in &mut runs {
            if r.start > 0 {
                while r.start < r.end && !on(r.start) {
                    r.start += 1;
                }
            }
            if r.end < points.len() {
                while r.end > r.start && !on(r.end - 1) {
                    r.end -= 1;
                }
            }
        }
    }
    runs.retain(|r| r.len() >= 2);
    let (first, last) = (runs.first()?.start, runs.last()?.end);
    let at = |i: usize| (points[i].lat, points[i].lon);
    let span = |a: usize, b: usize| -> Vec<(f64, f64)> { (a..b).map(at).collect() };
    let gaps = runs
        .windows(2)
        .map(|w| {
            let (l, e) = (w[0].end - 1, w[1].start);
            CoverageGap {
                leaves_at_m: along[l],
                enters_at_m: along[e],
                leaves: at(l),
                enters: at(e),
                leaves_near: coords(at(l)),
                enters_near: coords(at(e)),
                points: span(l, e + 1),
                bridged: true,
            }
        })
        .collect();
    let total = *along.last().unwrap_or(&0.0);
    let parts = runs
        .iter()
        .map(|r| CoveragePart {
            from_m: along[r.start],
            to_m: along[r.end - 1],
            from_near: coords(at(r.start)),
            to_near: coords(at(r.end - 1)),
        })
        .collect();
    let cut = CoverageCut {
        start_cut_m: along[first],
        end_cut_m: total - along[last - 1],
        enters_at_m: along[first],
        leaves_at_m: along[last - 1],
        enters: at(first),
        leaves: at(last - 1),
        enters_near: coords(at(first)),
        leaves_near: coords(at(last - 1)),
        gaps,
        start_points: if first > 0 {
            span(0, first + 1)
        } else {
            Vec::new()
        },
        end_points: if last < points.len() {
            span(last - 1, points.len())
        } else {
            Vec::new()
        },
        parts,
        choice: GapChoice::RideOn,
    };
    Some((runs, cut))
}

impl CoverageCut {
    /// The cut when the route ends at gap `k` (no built road joins its
    /// sides): the gaps after it go, the rest of the track is cut.
    fn ends_at_gap(&mut self, k: usize, points: &[GpxPoint], from: usize) {
        let g = &mut self.gaps[k];
        g.bridged = false;
        let total: f64 = points
            .windows(2)
            .map(|w| haversine_m(w[0].lat, w[0].lon, w[1].lat, w[1].lon))
            .sum();
        self.leaves_at_m = g.leaves_at_m;
        self.leaves = g.leaves;
        self.leaves_near = g.leaves_near.clone();
        self.end_cut_m = total - g.leaves_at_m;
        self.end_points = points[from..].iter().map(|p| (p.lat, p.lon)).collect();
        self.gaps.truncate(k + 1);
    }

    /// The cut when only part `k` of the track inside the built world is
    /// ridden (spec 4.7.5 Q5 (c)): no gaps, the rest of the track before
    /// and after it cut. `run` is the part's range of `points`.
    fn only_part(&mut self, k: usize, points: &[GpxPoint], run: std::ops::Range<usize>) {
        let total: f64 = points
            .windows(2)
            .map(|w| haversine_m(w[0].lat, w[0].lon, w[1].lat, w[1].lon))
            .sum();
        let p = self.parts[k].clone();
        let at = |i: usize| (points[i].lat, points[i].lon);
        self.choice = GapChoice::Part(k);
        self.gaps.clear();
        self.start_cut_m = p.from_m;
        self.end_cut_m = total - p.to_m;
        self.enters_at_m = p.from_m;
        self.leaves_at_m = p.to_m;
        self.enters = at(run.start);
        self.leaves = at(run.end - 1);
        self.enters_near = p.from_near;
        self.leaves_near = p.to_near;
        self.start_points = if run.start > 0 {
            (0..=run.start).map(at).collect()
        } else {
            Vec::new()
        };
        self.end_points = if run.end < points.len() {
            (run.end - 1..points.len()).map(at).collect()
        } else {
            Vec::new()
        };
    }
}

/// The name of the place nearest to `p` (package metres) within 15 km.
pub fn nearest_place(places: &[Place], p: [f64; 2]) -> Option<String> {
    places
        .iter()
        .map(|pl| {
            let d = (f64::from(pl.pos[0]) - p[0]).hypot(f64::from(pl.pos[1]) - p[1]);
            (d, pl)
        })
        .filter(|(d, _)| *d <= 15_000.0)
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.rank.cmp(&b.1.rank)))
        .map(|(_, pl)| pl.name.clone())
}

/// What was trimmed near home (G3).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Trimmed {
    /// Metres taken off the start and the end.
    pub start_m: f64,
    pub end_m: f64,
}

impl Trimmed {
    pub fn any(&self) -> bool {
        self.start_m > 0.0 || self.end_m > 0.0
    }

    /// The report's line, empty when nothing was trimmed.
    pub fn line(&self) -> Option<String> {
        let part = |what: &str, m: f64| (m > 0.0).then(|| format!("the {what} by {}", km(m)));
        let parts: Vec<String> = [part("start", self.start_m), part("end", self.end_m)]
            .into_iter()
            .flatten()
            .collect();
        (!parts.is_empty()).then(|| {
            format!(
                "trimmed near home: {} (on a residential street; option trim near home)",
                parts.join(", ")
            )
        })
    }
}

/// Whether a road of `class` is a street homes are on (G3).
pub fn is_home_street(class: RoadClass) -> bool {
    matches!(class, RoadClass::Residential | RoadClass::Service)
}

/// G3: takes up to [`HOME_TRIM_M`] off each end of `points` that lies on a
/// residential street of `net` (within [`HOME_ROAD_M`]) or in a
/// residential area (`residential_area`, where the caller knows land use);
/// never more than [`HOME_TRIM_MAX_SHARE`] of the track at one end. The
/// new end is interpolated on the track.
pub fn trim_near_home(
    points: &[GpxPoint],
    proj: Projection,
    net: &RoadNetwork,
    residential_area: Option<&dyn Fn([f64; 2]) -> bool>,
) -> (Vec<GpxPoint>, Trimmed) {
    let home = |p: &GpxPoint| {
        let at = proj.project(p.lat, p.lon);
        net.nearest_within(at, HOME_ROAD_M)
            .is_some_and(|(e, ..)| is_home_street(net.edge(e).class))
            || residential_area.is_some_and(|f| f(at))
    };
    if points.len() < 2 {
        return (points.to_vec(), Trimmed::default());
    }
    let total: f64 = points
        .windows(2)
        .map(|w| haversine_m(w[0].lat, w[0].lon, w[1].lat, w[1].lon))
        .sum();
    let cut = HOME_TRIM_M.min(total * HOME_TRIM_MAX_SHARE);
    let mut out = points.to_vec();
    let mut t = Trimmed::default();
    if home(&points[0]) && cut > 0.0 {
        out = drop_from_start(&out, cut);
        t.start_m = cut;
    }
    if home(&points[points.len() - 1]) && cut > 0.0 {
        out.reverse();
        out = drop_from_start(&out, cut);
        out.reverse();
        t.end_m = cut;
    }
    (out, t)
}

/// `points` without their first `m` metres (the new first point
/// interpolated).
fn drop_from_start(points: &[GpxPoint], m: f64) -> Vec<GpxPoint> {
    let mut along = 0.0;
    for (i, w) in points.windows(2).enumerate() {
        let d = haversine_m(w[0].lat, w[0].lon, w[1].lat, w[1].lon);
        if along + d >= m {
            let f = if d > 0.0 { (m - along) / d } else { 0.0 };
            let lerp = |a: f64, b: f64| a + (b - a) * f;
            let first = GpxPoint {
                lat: lerp(w[0].lat, w[1].lat),
                lon: lerp(w[0].lon, w[1].lon),
                ele: match (w[0].ele, w[1].ele) {
                    (Some(a), Some(b)) => Some(lerp(a, b)),
                    (a, b) => a.or(b),
                },
            };
            let mut out = vec![first];
            out.extend_from_slice(&points[i + 1..]);
            return out;
        }
        along += d;
    }
    points[points.len().saturating_sub(2)..].to_vec()
}

/// The world a track is matched onto.
pub struct WorldView<'a> {
    pub net: &'a RoadNetwork,
    pub projection: Projection,
    /// The package line of the route text (the world's name and graph
    /// fingerprint).
    pub package: Option<(&'a str, u64)>,
    /// Whether a point (latitude, longitude) lies in the built world (spec
    /// 4.7.5 E5: the world's [`crate::coverage::Coverage`]).
    pub inside: &'a dyn Fn(f64, f64) -> bool,
    /// The world's places (the report's "near X").
    pub places: &'a [Place],
    /// Residential land use, where the caller has it (G3).
    pub residential_area: Option<&'a dyn Fn([f64; 2]) -> bool>,
}

/// A GPX imported onto a world (what the report and the save need).
#[derive(Debug, Clone)]
pub struct GpxImport {
    pub name: String,
    /// The stripped GPX kept beside the route (G6).
    pub kept_gpx: String,
    /// The route text (`ocw-graph-route 1`, with its `track` steps, G1
    /// (b)) – what a hosted ride shares.
    pub route_text: String,
    /// The matcher's report (length, matched share, off-road parts).
    pub matched: RouteMatch,
    pub thinned: Option<Thinned>,
    /// Where the track was cut at the edge of the built world (spec 4.7.5
    /// W3 (a), E5): before it enters, after it leaves, the gaps.
    pub cut: Option<CoverageCut>,
    /// What was chosen for the gaps (spec 4.7.5 Q5 (c)) – kept in the
    /// route file ([`RouteOrigin::gap`]) for a rematch.
    pub gap: GapChoice,
    pub trimmed: Trimmed,
    /// Climbing of one lap (m).
    pub climb_m: f64,
    /// The matched route as latitude / longitude, every ~25 m (the
    /// preview map).
    pub preview: Vec<(f64, f64)>,
    /// For each point of [`Self::preview`]: on an off-road part (the
    /// preview draws those in another colour).
    pub preview_offroad: Vec<bool>,
}

impl GpxImport {
    /// Gives the route another name (the preview's *Name*, `--name`): the
    /// name and the route text's `name` line.
    pub fn rename(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        self.name = name.to_string();
        self.route_text = rename_route_text(&self.route_text, name);
        self.matched.text = self.route_text.clone();
    }

    /// Length of the off-road parts of the route as matched (m).
    pub fn off_road_m(&self) -> f64 {
        self.matched.off_road_length_m
    }

    /// The route's off-road parts (its `track` steps, G1 (b)).
    pub fn off_road_parts(&self) -> usize {
        self.matched.report.plan.tracks.len()
    }

    /// Length of the route (m).
    pub fn length_m(&self) -> f64 {
        self.matched.route_length_m
    }

    /// The report: the matcher's summary, then the length, climb and
    /// matched share, the cut, the trimming and the thinning.
    pub fn summary(&self) -> String {
        let mut s = self.matched.report.summary();
        s.push_str(&format!(
            "\n  {}, {:.0} m climbing, {:.0} % on the roads",
            km(self.length_m()),
            self.climb_m,
            self.matched.matched_pct
        ));
        if let Some(c) = &self.cut {
            for l in c.lines() {
                s.push_str(&format!("\n  {l}"));
            }
        }
        if let Some(l) = self.trimmed.line() {
            s.push_str(&format!("\n  {l}"));
        }
        if let Some(t) = &self.thinned {
            s.push_str(&format!(
                "\n  thinned from {} to {} points (within {:.1} m)",
                t.from, t.to, t.tolerance_m
            ));
        }
        s
    }
}

/// A matched route passes a part of the track after a gap when it comes
/// this near one of its points (m).
const BRIDGED_NEAR_M: f64 = 150.0;

/// Imports `prep` onto `view` with `opts`: cut at the edge of the built
/// world ([`coverage_cut`], spec 4.7.5 E5), trimmed near home (G3),
/// matched with its off-road parts, reported. The parts inside are
/// matched together, so the route rides on after a gap where the built
/// roads join its two sides; where they do not, the route ends at the gap
/// and the rest is cut. Errors: entirely outside the built world, nothing
/// left after trimming, or the matcher's error.
pub fn import_on_network(
    prep: &Prepared,
    view: &WorldView,
    opts: &ImportOptions,
) -> Result<GpxImport, String> {
    let all = &prep.gpx.points;
    let near_road = |lat: f64, lon: f64| {
        view.net
            .nearest_within(view.projection.project(lat, lon), ROAD_NEAR_M)
            .is_some()
    };
    let (runs, mut cut) = coverage_cut_on_roads(all, view.inside, &near_road)
        .ok_or_else(|| "the GPX lies entirely outside the built world".to_string())?;
    let name_of =
        |(lat, lon): (f64, f64)| nearest_place(view.places, view.projection.project(lat, lon));
    if let Some(n) = name_of(cut.enters) {
        cut.enters_near = n;
    }
    if let Some(n) = name_of(cut.leaves) {
        cut.leaves_near = n;
    }
    for g in &mut cut.gaps {
        if let Some(n) = name_of(g.leaves) {
            g.leaves_near = n;
        }
        if let Some(n) = name_of(g.enters) {
            g.enters_near = n;
        }
    }
    for (p, r) in cut.parts.iter_mut().zip(&runs) {
        let (a, b) = (r.start, r.end - 1);
        if let Some(n) = name_of((all[a].lat, all[a].lon)) {
            p.from_near = n;
        }
        if let Some(n) = name_of((all[b].lat, all[b].lon)) {
            p.to_near = n;
        }
    }
    // The host's choice for the gaps (spec 4.7.5 Q5 (c)).
    let runs = match opts.gap {
        _ if runs.len() < 2 => runs,
        GapChoice::RideOn => runs,
        GapChoice::EndAtGap => {
            cut.choice = GapChoice::EndAtGap;
            cut.ends_at_gap(0, all, runs[0].end - 1);
            vec![runs[0].clone()]
        }
        GapChoice::Part(k) => {
            let k = k.min(runs.len() - 1);
            cut.only_part(k, all, runs[k].clone());
            vec![runs[k].clone()]
        }
    };
    let params = MatchParams::default().with_rule(opts.rule);
    // The parts up to `upto` (all of them first; fewer when a gap is not
    // bridged).
    let mut upto = runs.len();
    let (mut matched, trimmed) = loop {
        let kept: Vec<GpxPoint> = runs[..upto]
            .iter()
            .flat_map(|r| all[r.clone()].iter().copied())
            .collect();
        let (points, trimmed) = if opts.trim_near_home {
            trim_near_home(&kept, view.projection, view.net, view.residential_area)
        } else {
            (kept, Trimmed::default())
        };
        let gpx = Gpx {
            name: Some(prep.name.clone()),
            points,
            segments: Vec::new(),
        };
        let result = match_gpx_report_with(
            view.net,
            view.projection,
            &gpx,
            &prep.name,
            view.package,
            &params,
        );
        // The first part after a gap the route does not reach.
        let missed = match &result {
            Ok(m) => {
                let line: Vec<[f64; 2]> = m
                    .report
                    .plan
                    .points_marked(view.net, 25.0)
                    .into_iter()
                    .map(|(p, _)| p)
                    .collect();
                (1..upto).find(|&k| !passes(&line, &all[runs[k].clone()], view.projection))
            }
            Err(_) if upto > 1 => Some(upto - 1),
            Err(_) => None,
        };
        match (result, missed) {
            (Ok(m), None) => break (m, trimmed),
            (Err(e), None) => return Err(e.to_string()),
            (_, Some(k)) => {
                // The route ends at gap k – 1.
                cut.ends_at_gap(k - 1, all, runs[k - 1].end - 1);
                if let Some(n) = name_of(cut.leaves) {
                    cut.leaves_near = n;
                }
                upto = k;
            }
        }
    };
    // Off-road parts take the world's heights where it has them (spec
    // 2.2.1, M7).
    let plan = matched.report.plan.clone().with_ground(view.net);
    let route_text = GraphRoute::from_plan(&plan, view.net).to_text(view.package);
    matched.text = route_text.clone();
    matched.report.plan = plan;
    let plan = &matched.report.plan;
    let climb_m = plan.elevation_gain_m(view.net);
    let (preview, preview_offroad) = plan
        .points_marked(view.net, 25.0)
        .into_iter()
        .map(|(p, off)| (view.projection.unproject(p), off))
        .unzip();
    Ok(GpxImport {
        name: prep.name.clone(),
        kept_gpx: prep.kept_gpx.clone(),
        route_text,
        matched,
        thinned: prep.thinned,
        gap: opts.gap,
        cut: cut.cut().then_some(cut),
        trimmed,
        climb_m,
        preview,
        preview_offroad,
    })
}

/// Whether the polyline `line` (package metres) comes within
/// [`BRIDGED_NEAR_M`] of one of `points`.
fn passes(line: &[[f64; 2]], points: &[GpxPoint], proj: Projection) -> bool {
    let near2 = BRIDGED_NEAR_M * BRIDGED_NEAR_M;
    points.iter().any(|p| {
        let q = proj.project(p.lat, p.lon);
        line.windows(2).any(|w| seg_d2(q, w[0], w[1]) <= near2)
    })
}

/// `route_text` (an `ocw-graph-route 1` text) with its `name` line set to
/// `name` (added after the first line when it has none).
pub fn rename_route_text(route_text: &str, name: &str) -> String {
    // One line; a `#` stays (the name line is no comment, `GraphRoute::parse`).
    let line = format!("name {}", name.replace(['\n', '\r'], " ").trim());
    let mut done = false;
    let mut out = String::with_capacity(route_text.len() + line.len());
    for (i, l) in route_text.lines().enumerate() {
        if !done && l.starts_with("name ") {
            out.push_str(&line);
            done = true;
        } else {
            out.push_str(l);
        }
        out.push('\n');
        if i == 0 && !done && !route_text.lines().any(|l| l.starts_with("name ")) {
            out.push_str(&line);
            out.push('\n');
            done = true;
        }
    }
    out
}

/// What a hosted ride shares of an imported route (G1 (b), G5 (b)): the
/// route text with its `track` steps and its world line, without the line
/// naming the kept GPX – the riders who join do not get the GPX (G3), so a
/// joiner's saved copy is never matched again from a file it lacks.
pub fn shared_route_text(route_text: &str) -> String {
    route_text
        .lines()
        .filter(|l| !l.starts_with(ORIGIN_GPX))
        .map(|l| format!("{l}\n"))
        .collect()
}

/// The world an imported route was matched on (its `# gpx-world` line:
/// id, version, graph fingerprint), also in a shared copy without the
/// kept GPX's line ([`shared_route_text`]).
pub fn origin_world(route_text: &str) -> Option<(String, String, u64)> {
    route_text.lines().find_map(|l| {
        let w = l.strip_prefix(ORIGIN_WORLD)?;
        let v: Vec<&str> = w.split_whitespace().collect();
        let [id, version, fp] = v[..] else {
            return None;
        };
        Some((
            id.replace('_', " "),
            if version == "-" {
                String::new()
            } else {
                version.to_string()
            },
            u64::from_str_radix(fp, 16).ok()?,
        ))
    })
}

/// The host's choice for the gaps written in `route_text` (its
/// `# gpx-gap` line, also in a shared copy; spec 4.7.5 Q5 (c)); ride on
/// without one.
pub fn gap_of(route_text: &str) -> GapChoice {
    route_text
        .lines()
        .find_map(|l| l.strip_prefix(ORIGIN_GAP))
        .and_then(GapChoice::parse)
        .unwrap_or_default()
}

/// Where an imported route came from (G6 (a)): the kept GPX beside it and
/// the world version it was matched on. Stored as comment lines of the
/// route text, so every app reads the route as before.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteOrigin {
    /// The kept GPX's file name, in the route file's folder.
    pub gpx_file: String,
    /// The world's id (`grid/32n/liechtenstein`, a package's name).
    pub world: String,
    /// The world's version ("2026.12.15"; empty for a package).
    pub version: String,
    /// The road graph's fingerprint it was matched on.
    pub fingerprint: u64,
    /// The import's options (G3: trim near home).
    pub trim_near_home: bool,
    /// What the host chose for the gaps (spec 4.7.5 Q5 (c)); written only
    /// when it is not the default (ride on).
    pub gap: GapChoice,
}

const ORIGIN_GPX: &str = "# gpx-source ";
const ORIGIN_GAP: &str = "# gpx-gap ";
const ORIGIN_WORLD: &str = "# gpx-world ";
const ORIGIN_TRIM: &str = "# gpx-trim ";

impl RouteOrigin {
    /// `route_text` with these lines after its first line (replacing older
    /// ones).
    pub fn put_into(&self, route_text: &str) -> String {
        let mut lines = route_text.lines().filter(|l| {
            !l.starts_with(ORIGIN_GPX)
                && !l.starts_with(ORIGIN_WORLD)
                && !l.starts_with(ORIGIN_TRIM)
                && !l.starts_with(ORIGIN_GAP)
        });
        let mut s = String::new();
        if let Some(first) = lines.next() {
            s.push_str(first);
            s.push('\n');
        }
        s.push_str(&format!(
            "{ORIGIN_GPX}{}\n",
            self.gpx_file.replace('\n', " ")
        ));
        s.push_str(&format!(
            "{ORIGIN_WORLD}{} {} {:016x}\n",
            self.world.replace(' ', "_"),
            if self.version.is_empty() {
                "-"
            } else {
                &self.version
            },
            self.fingerprint
        ));
        s.push_str(&format!(
            "{ORIGIN_TRIM}{}\n",
            if self.trim_near_home { "yes" } else { "no" }
        ));
        if self.gap != GapChoice::RideOn {
            s.push_str(&format!("{ORIGIN_GAP}{}\n", self.gap.word()));
        }
        for l in lines {
            s.push_str(l);
            s.push('\n');
        }
        s
    }

    /// The origin written into `route_text`, if any.
    pub fn read(route_text: &str) -> Option<Self> {
        let mut gpx_file = None;
        let mut world = None;
        let mut trim = true;
        let mut gap = GapChoice::RideOn;
        for l in route_text.lines() {
            if let Some(f) = l.strip_prefix(ORIGIN_GPX) {
                gpx_file = Some(f.trim().to_string());
            } else if let Some(w) = l.strip_prefix(ORIGIN_WORLD) {
                let v: Vec<&str> = w.split_whitespace().collect();
                let [id, version, fp] = v[..] else {
                    return None;
                };
                world = Some((
                    id.replace('_', " "),
                    if version == "-" {
                        String::new()
                    } else {
                        version.to_string()
                    },
                    u64::from_str_radix(fp, 16).ok()?,
                ));
            } else if let Some(t) = l.strip_prefix(ORIGIN_TRIM) {
                trim = t.trim() != "no";
            } else if let Some(g) = l.strip_prefix(ORIGIN_GAP) {
                gap = GapChoice::parse(g).unwrap_or_default();
            }
        }
        let (world, version, fingerprint) = world?;
        Some(Self {
            gpx_file: gpx_file?,
            world,
            version,
            fingerprint,
            trim_near_home: trim,
            gap,
        })
    }

    /// G6: whether the route must be matched again on the world now
    /// loaded – its graph fingerprint or (when known) its version differs.
    pub fn needs_rematch(&self, version: Option<&str>, fingerprint: u64) -> bool {
        fingerprint != self.fingerprint
            || version
                .is_some_and(|v| !v.is_empty() && !self.version.is_empty() && v != self.version)
    }
}

/// G6: matches a route again from its kept GPX on `view` (the world's new
/// version) with the options it was imported with (`rule`: the route's
/// stored off-road rule); returns the new route text with its origin
/// naming the new version.
pub fn rematch(
    kept_gpx: &str,
    origin: &RouteOrigin,
    rule: OffRoadRule,
    view: &WorldView,
    version: &str,
) -> Result<(String, GpxImport), String> {
    let opts = ImportOptions {
        name: None,
        rule,
        trim_near_home: origin.trim_near_home,
        gap: origin.gap,
    };
    let prep = prepare(kept_gpx, &opts)?;
    let imp = import_on_network(&prep, view, &opts)?;
    let o = RouteOrigin {
        version: version.to_string(),
        fingerprint: view.package.map_or(view.net.fingerprint(), |p| p.1),
        ..origin.clone()
    };
    Ok((o.put_into(&imp.route_text), imp))
}

#[cfg(test)]
mod tests;
