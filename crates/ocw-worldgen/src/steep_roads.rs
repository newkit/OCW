//! Rideable ways steeper than [`STEEP`] as they are ridden, each with the
//! reason (spec 4.3 *Steep roads are listed with their reason*).
//!
//! The profile check ([`crate::profile_check`]) reads the stored profiles.
//! A rider rides the drawn surface: the profile, but on a junction surface,
//! a stored place or a bigger way's ground that one's height. So this check
//! walks every way metre by metre on [`RoadNetwork::surface_height`], what
//! the server, the prediction and the bots ride and both apps draw, and
//! compares it with the elevation model where the build has it.

use ocw_world::RoadNetwork;
use ocw_world::graph::RoadClass;

use crate::par;
use crate::profile::{MAX_GRADE, grade_limit};
use crate::surface_solve::point_along;

/// A way is listed where it is steeper than this over [`WINDOW_M`].
pub const STEEP: f64 = MAX_GRADE;
/// The length a grade is measured over (m): about a wheelbase and a half,
/// so a step in the surface shows as what it is, not averaged away.
pub const WINDOW_M: f64 = 3.0;
/// The ground's grade is taken over this (m): two cells of a 5 m model.
pub const GROUND_WINDOW_M: f64 = 10.0;
/// … and searched this far around the stretch (m): the centre line and the
/// model may be shifted against each other.
const GROUND_REACH_M: f64 = 10.0;
/// The ground explains a way that is at most this much steeper than it.
pub const GROUND_SLACK: f64 = 0.05;
/// A surface this far off the way's own profile (m) is a step in it.
pub const STEP_M: f64 = 0.5;
/// Two steep stretches closer than this are one (m).
const JOIN_M: f64 = 5.0;

/// Why a way is that steep, in the order asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reason {
    /// The surface ridden there leaves the way's own profile by over
    /// [`STEP_M`]: a place's or junction's surface at another height. No
    /// road has this.
    SurfaceStep,
    /// The ground is that steep: a real steep street or path.
    Ground,
    /// A bridge or tunnel, or the ramp at its end.
    Structure,
    /// A short street between two junctions, whose heights its ends give.
    Connector,
    /// Within reach of one junction, whose surface it has to meet.
    Junction,
    /// Neither: the road's profile itself.
    Profile,
    /// Steep by its profile; no elevation data at hand to compare with.
    NoGround,
}

impl Reason {
    pub const ALL: [Reason; 7] = [
        Reason::SurfaceStep,
        Reason::Ground,
        Reason::Structure,
        Reason::Connector,
        Reason::Junction,
        Reason::Profile,
        Reason::NoGround,
    ];

    /// Its name in the lists and in the finding `road.steep.NAME`.
    pub fn name(self) -> &'static str {
        match self {
            Reason::SurfaceStep => "surface_step",
            Reason::Ground => "ground",
            Reason::Structure => "structure",
            Reason::Connector => "connector",
            Reason::Junction => "junction",
            Reason::Profile => "profile",
            Reason::NoGround => "no_ground",
        }
    }
}

/// A steep stretch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Steep {
    pub edge: usize,
    /// From – to (m along the edge).
    pub from_m: f64,
    pub to_m: f64,
    /// Its steepest [`WINDOW_M`], rising from the edge's `from` end, and
    /// where that is.
    pub grade: f64,
    pub at_m: f64,
    /// The steepest the way's own profile is there.
    pub profile: f64,
    /// The steepest the ground is there in the same direction.
    pub ground: Option<f64>,
    pub reason: Reason,
}

/// A junction's surface and the ramp to it reach this far (m).
const JUNCTION_REACH_M: f64 = 20.0;
/// The ramp at a bridge's or tunnel's end (m).
const RAMP_M: f64 = 40.0;

/// Every steep stretch of `net`, by edge. `ground`: the elevation model.
pub fn find(
    net: &RoadNetwork,
    ground: Option<&(dyn Fn([f64; 2]) -> Option<f64> + Sync)>,
) -> Vec<Steep> {
    let g = net.graph();
    let adj = g.adjacency();
    let edges: Vec<usize> = (0..g.edges.len())
        .filter(|&i| {
            let e = &g.edges[i];
            !e.is_tombstone() && e.points.len() >= 2 && e.profile.len() >= 2 && e.length_m() >= 1.0
        })
        .collect();
    par::map(&edges, par::threads(), |&ei| {
        let e = &g.edges[ei];
        let len = e.length_m();
        let n = len.floor().max(1.0) as usize;
        let step = len / n as f64;
        let at = |i: usize| point_along(&e.points, step * i as f64);
        let own: Vec<f64> = (0..=n)
            .map(|i| net.geometry(ei).point_at(step * i as f64)[1])
            .collect();
        let ridden: Vec<f64> = (0..=n)
            .map(|i| net.surface_height(ei, step * i as f64, at(i)))
            .collect();
        let w = ((WINDOW_M / step).round() as usize).clamp(1, n);
        let grade = |h: &[f64], i: usize| (h[i + w] - h[i]) / (w as f64 * step);
        // The stretches of windows over the limit, joined.
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for i in (0..=n - w).filter(|&i| grade(&ridden, i).abs() > STEEP + 1e-6) {
            match runs.last_mut() {
                Some(r) if (i as f64 - r.1 as f64) * step <= JOIN_M => r.1 = i + w,
                _ => runs.push((i, i + w)),
            }
        }
        let steepest = |h: &[f64], a: usize, b: usize| {
            (a..=(b - w).max(a))
                .map(|i| (i, grade(h, i)))
                .max_by(|x, y| x.1.abs().total_cmp(&y.1.abs()))
                .unwrap_or((a, 0.0))
        };
        let degree = |v: u32| adj[v as usize].len();
        let structure = |v: u32| {
            (adj[v as usize].iter()).any(|&x| g.edges[x].bridge || g.edges[x].tunnel)
        };
        runs.into_iter()
            .map(|(a, b)| {
                let (from_m, to_m) = (a as f64 * step, b as f64 * step);
                let (at_i, worst) = steepest(&ridden, a, b);
                let profile = steepest(&own, a, b).1;
                let stepped = (a.saturating_sub(w)..=(b + w).min(n))
                    .any(|i| (ridden[i] - own[i]).abs() > STEP_M);
                let ground =
                    ground.and_then(|f| ground_grade(&e.points, len, f, from_m, to_m, worst));
                let near = |v: u32, d: f64, reach: f64| (d <= reach).then_some(v);
                let ends = |reach: f64| {
                    [
                        near(e.from.0, from_m, reach),
                        near(e.to.0, len - to_m, reach),
                    ]
                    .into_iter()
                    .flatten()
                };
                let reason = if stepped && profile.abs() <= STEEP {
                    Reason::SurfaceStep
                } else if ground.is_some_and(|x| x.abs() + GROUND_SLACK >= worst.abs()) {
                    Reason::Ground
                } else if e.bridge || e.tunnel || ends(RAMP_M).any(structure) {
                    Reason::Structure
                } else if ground.is_none() {
                    Reason::NoGround
                } else if len <= crate::surface_solve::CONNECTOR_MAX_M
                    && degree(e.from.0) >= 3
                    && degree(e.to.0) >= 3
                {
                    Reason::Connector
                } else if ends(JUNCTION_REACH_M).any(|v| degree(v) >= 3) {
                    Reason::Junction
                } else {
                    Reason::Profile
                };
                Steep {
                    edge: ei,
                    from_m,
                    to_m,
                    grade: worst,
                    at_m: (at_i as f64 + 0.5 * w as f64) * step,
                    profile,
                    ground,
                    reason,
                }
            })
            .collect::<Vec<_>>()
    })
    .into_iter()
    .flatten()
    .collect()
}

/// The steepest [`GROUND_WINDOW_M`] of the ground along the way round
/// `from` – `to`, climbing the way `like` does (0 where it nowhere does).
fn ground_grade(
    points: &[[f64; 2]],
    len: f64,
    ground: &(dyn Fn([f64; 2]) -> Option<f64> + Sync),
    from: f64,
    to: f64,
    like: f64,
) -> Option<f64> {
    let (a, b) = (
        (from - GROUND_REACH_M).max(0.0),
        (to + GROUND_REACH_M).min(len),
    );
    let w = GROUND_WINDOW_M.min(b - a);
    let mut best: Option<f64> = None;
    let mut s = a;
    while s + w <= b + 1e-9 {
        if let (Some(h0), Some(h1)) = (
            ground(point_along(points, s)),
            ground(point_along(points, s + w)),
        ) {
            let x = ((h1 - h0) / w * like.signum()).max(0.0);
            best = Some(best.map_or(x, |b| b.max(x)));
        }
        s += 1.0;
    }
    best.map(|x| x * like.signum())
}

/// How many stretches and metres per reason, roads (with a grade limit)
/// and paths and tracks apart.
pub fn summary(net: &RoadNetwork, found: &[Steep]) -> String {
    let limited = |c: RoadClass| grade_limit(c).is_some();
    let part = |roads: bool| {
        let of: Vec<&Steep> = found
            .iter()
            .filter(|s| limited(net.edge(s.edge).class) == roads)
            .collect();
        let mut out = format!(
            "{} stretches, {:.0} m",
            of.len(),
            of.iter().map(|s| s.to_m - s.from_m).sum::<f64>()
        );
        for r in Reason::ALL {
            let v: Vec<_> = of.iter().filter(|s| s.reason == r).collect();
            if !v.is_empty() {
                let worst = v.iter().map(|s| s.grade.abs()).fold(0.0, f64::max);
                out += &format!(", {} {} (up to {:.0} %)", r.name(), v.len(), worst * 100.0);
            }
        }
        out
    };
    format!(
        "ways steeper than {:.0} % as ridden: roads {}; paths and tracks {}",
        STEEP * 100.0,
        part(true),
        part(false)
    )
}
