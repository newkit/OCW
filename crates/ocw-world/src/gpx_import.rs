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
//! 2. **Cut at the world's edge** ([`world_edge_cut`], G2, temporary): the
//!    track is matched from where it enters the world to where it leaves
//!    it; the rest is cut and the report says where. The one function the
//!    later "edge of the built world" replaces.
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
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            name: None,
            rule: OffRoadRule::default(),
            trim_near_home: true,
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

/// Where a track was cut at the world's edge (G2).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WorldEdgeCut {
    /// The track before it enters the world (m; 0: it starts inside).
    pub start_cut_m: f64,
    /// The track after it leaves the world (m; 0: it ends inside).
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
}

impl WorldEdgeCut {
    /// Whether anything was cut.
    pub fn cut(&self) -> bool {
        self.start_cut_m > 0.0 || self.end_cut_m > 0.0
    }

    /// The report's lines ("leaves this world after 41 km near Vaduz; the
    /// last 23 km are cut").
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.start_cut_m > 0.0 {
            out.push(format!(
                "enters this world after {} near {}; the first {} are cut",
                km(self.enters_at_m),
                self.enters_near,
                km(self.start_cut_m)
            ));
        }
        if self.end_cut_m > 0.0 {
            out.push(format!(
                "leaves this world after {} near {}; the last {} are cut",
                km(self.leaves_at_m),
                self.leaves_near,
                km(self.end_cut_m)
            ));
        }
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

/// G2 (temporary; the "edge of the built world" of the one-world concept
/// replaces this one function): the part of `points` that lies in the
/// world – from the first point `inside` to the last one before the track
/// leaves again – as the range of points kept and where it was cut;
/// `None` when no point lies inside (the GPX is refused). A track that
/// leaves and comes back is cut where it first leaves.
pub fn world_edge_cut(
    points: &[GpxPoint],
    inside: &dyn Fn(f64, f64) -> bool,
) -> Option<(std::ops::Range<usize>, WorldEdgeCut)> {
    let first = points.iter().position(|p| inside(p.lat, p.lon))?;
    let end = points[first..]
        .iter()
        .position(|p| !inside(p.lat, p.lon))
        .map_or(points.len(), |k| first + k);
    if end - first < 2 {
        return None;
    }
    let along = |a: usize, b: usize| -> f64 {
        points[a..b.max(a)]
            .windows(2)
            .map(|w| haversine_m(w[0].lat, w[0].lon, w[1].lat, w[1].lon))
            .sum()
    };
    let start_cut_m = along(0, first + 1);
    let leaves_at_m = start_cut_m + along(first, end);
    let end_cut_m = along(end - 1, points.len());
    let at = |i: usize| (points[i].lat, points[i].lon);
    let coords = |(lat, lon): (f64, f64)| {
        format!(
            "{:.3} {}, {:.3} {}",
            lat.abs(),
            if lat >= 0.0 { "N" } else { "S" },
            lon.abs(),
            if lon >= 0.0 { "E" } else { "W" }
        )
    };
    Some((
        first..end,
        WorldEdgeCut {
            start_cut_m,
            end_cut_m,
            enters_at_m: start_cut_m,
            leaves_at_m,
            enters: at(first),
            leaves: at(end - 1),
            enters_near: coords(at(first)),
            leaves_near: coords(at(end - 1)),
        },
    ))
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
    /// Whether a point (latitude, longitude) lies in the world (G2).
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
    /// Where the track was cut at the world's edge (G2).
    pub cut: Option<WorldEdgeCut>,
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

/// Imports `prep` onto `view` with `opts`: cut at the world's edge (G2),
/// trimmed near home (G3), matched with its off-road parts, reported.
/// Errors: entirely outside the world, nothing left after trimming, or
/// the matcher's error.
pub fn import_on_network(
    prep: &Prepared,
    view: &WorldView,
    opts: &ImportOptions,
) -> Result<GpxImport, String> {
    let (range, mut cut) = world_edge_cut(&prep.gpx.points, view.inside)
        .ok_or_else(|| "the GPX lies entirely outside this world".to_string())?;
    let name_of =
        |(lat, lon): (f64, f64)| nearest_place(view.places, view.projection.project(lat, lon));
    if let Some(n) = name_of(cut.enters) {
        cut.enters_near = n;
    }
    if let Some(n) = name_of(cut.leaves) {
        cut.leaves_near = n;
    }
    let kept = &prep.gpx.points[range];
    let (points, trimmed) = if opts.trim_near_home {
        trim_near_home(kept, view.projection, view.net, view.residential_area)
    } else {
        (kept.to_vec(), Trimmed::default())
    };
    let gpx = Gpx {
        name: Some(prep.name.clone()),
        points,
        segments: Vec::new(),
    };
    let params = MatchParams::default().with_rule(opts.rule);
    let mut matched = match_gpx_report_with(
        view.net,
        view.projection,
        &gpx,
        &prep.name,
        view.package,
        &params,
    )
    .map_err(|e| e.to_string())?;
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
        cut: cut.cut().then_some(cut),
        trimmed,
        climb_m,
        preview,
        preview_offroad,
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
}

const ORIGIN_GPX: &str = "# gpx-source ";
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
            }
        }
        let (world, version, fingerprint) = world?;
        Some(Self {
            gpx_file: gpx_file?,
            world,
            version,
            fingerprint,
            trim_near_home: trim,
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
