//! Steep stretches of the road surface in the ride model (spec 4.3).
//!
//! A stored profile alone misses, for example, a junction on another
//! level. Walk the centreline with [`RoadNetwork::surface_height`], which
//! also sees places, junctions and a larger road carrying a smaller one.
//! A particular route can cut a corner differently. Its instantaneous
//! grade can be much steeper than a three metre average.

use ocw_world::RoadNetwork;
use ocw_world::graph::RoadClass;

use crate::par;
use crate::profile::{MAX_GRADE, grade_limit};

/// All classes are listed at the same threshold. Paths and tracks have
/// no grade limit and are counted separately.
pub const STEEP: f64 = MAX_GRADE;
/// Length of a grade sample in metres, shortened only on shorter edges.
pub const WINDOW_M: usize = 3;
/// Compare with two cells of a 5 m terrain model.
const GROUND_WINDOW_M: f64 = 10.0;
/// Allow for horizontal error in the centreline or terrain model.
const GROUND_REACH_M: f64 = 10.0;
/// Difference in grade, in either direction, for terrain agreement.
const GROUND_SLACK: f64 = 0.05;
/// A change in *rise* of more than half a metre compared to the profile
/// in the same window. A constant offset alone does not make a step.
const STEP_M: f64 = 0.5;
/// Join windows of the same sign across gaps of at most this many metres.
const JOIN_M: f64 = 5.0;
const JUNCTION_REACH_M: f64 = 20.0;
const RAMP_M: f64 = 40.0;

/// Optional source elevations, independent of the built road surface.
pub type Ground<'a> = Option<&'a (dyn Fn([f64; 2]) -> Option<f64> + Sync)>;

/// A clue for investigating a stretch, not a judgement of its real grade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    SurfaceStep,
    Structure,
    Ground,
    Connector,
    Junction,
    Profile,
    NoGround,
}

impl Reason {
    pub const ALL: [Reason; 7] = [
        Self::SurfaceStep,
        Self::Structure,
        Self::Ground,
        Self::Connector,
        Self::Junction,
        Self::Profile,
        Self::NoGround,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::SurfaceStep => "surface_step",
            Self::Structure => "structure",
            Self::Ground => "ground",
            Self::Connector => "connector",
            Self::Junction => "junction",
            Self::Profile => "profile",
            Self::NoGround => "no_ground",
        }
    }
}

/// A stretch, in metres from the edge's start. All grades are signed
/// fractions in that direction, even on a one-way street.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Steep {
    pub edge: usize,
    pub from_m: f64,
    pub to_m: f64,
    /// Steepest window and its midpoint.
    pub grade: f64,
    pub at_m: f64,
    /// The edge's own grade over exactly that window.
    pub profile: f64,
    /// Nearest match in grade in the source terrain around the window.
    pub ground: Option<f64>,
    pub reason: Reason,
}

#[derive(Clone, Copy)]
struct Window {
    at: f64,
    grade: f64,
    profile: f64,
}

struct Run {
    from: f64,
    to: f64,
    peak: Window,
}

/// Exact 3 m windows at 1 m intervals plus the window ending at the last
/// vertex. Reuse each height as both ends of a window for long roads.
fn stretches(len: f64, sample: impl Fn(f64) -> [f64; 2]) -> Vec<Run> {
    let width = len.min(WINDOW_M as f64);
    let mut runs: Vec<Run> = Vec::new();
    let mut push = |end: f64, a: [f64; 2], b: [f64; 2]| {
        let grade = (b[0] - a[0]) / width;
        if grade.abs() <= STEEP + 1e-6 {
            return;
        }
        let win = Window {
            at: end - width * 0.5,
            grade,
            profile: (b[1] - a[1]) / width,
        };
        if let Some(run) = runs.last_mut()
            && end - width - run.to <= JOIN_M
            && grade.signum() == run.peak.grade.signum()
        {
            run.to = end;
            if grade.abs() > run.peak.grade.abs() {
                run.peak = win;
            }
        } else {
            runs.push(Run {
                from: end - width,
                to: end,
                peak: win,
            });
        }
    };
    if len <= WINDOW_M as f64 {
        push(len, sample(0.0), sample(len));
        return runs;
    }
    let mut last = [[0.0; 2]; WINDOW_M];
    for i in 0..=len.floor() as usize {
        let h = sample(i as f64);
        if i >= WINDOW_M {
            push(i as f64, last[i % WINDOW_M], h);
        }
        last[i % WINDOW_M] = h;
    }
    if len.fract() > 1e-6 {
        push(len, sample(len - width), sample(len));
    }
    runs
}

/// Every steep stretch, in graph order, including ways a rider can enter
/// only manually (spec 2.2.1).
pub fn find(net: &RoadNetwork, ground: Ground<'_>) -> Vec<Steep> {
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
        let geom = net.geometry(ei);
        let len = geom.length();
        let runs = stretches(len, |s| {
            let [x, h, z] = geom.point_at(s);
            [net.surface_height(ei, s, [x, z]), h]
        });
        let at = |s| {
            let [x, _, z] = geom.point_at(s);
            [x, z]
        };
        let ends = [(e.from.0 as usize, 0.0), (e.to.0 as usize, len)];
        let junction = |v: usize| adj[v].len() >= 3;
        let structure = |v: usize| {
            adj[v]
                .iter()
                .any(|&i| g.edges[i].bridge || g.edges[i].tunnel)
        };
        runs.into_iter()
            .map(|r| {
                let w = r.peak;
                let near = |d: f64| {
                    ends.iter()
                        .filter_map(move |&(v, s)| ((s - w.at).abs() <= d).then_some(v))
                };
                let ground = ground.and_then(|sample| ground_grade(len, w, |s| sample(at(s))));
                let reason = if (w.grade - w.profile).abs() * len.min(WINDOW_M as f64) > STEP_M {
                    Reason::SurfaceStep
                } else if e.bridge || e.tunnel || near(RAMP_M).any(structure) {
                    Reason::Structure
                } else if ground.is_some_and(|x| (x - w.grade).abs() <= GROUND_SLACK) {
                    Reason::Ground
                } else if len <= crate::surface_solve::CONNECTOR_MAX_M
                    && ends.iter().all(|&(v, _)| junction(v))
                {
                    Reason::Connector
                } else if near(JUNCTION_REACH_M).any(junction) {
                    Reason::Junction
                } else if ground.is_none() {
                    Reason::NoGround
                } else {
                    Reason::Profile
                };
                Steep {
                    edge: ei,
                    from_m: r.from,
                    to_m: r.to,
                    grade: w.grade,
                    at_m: w.at,
                    profile: w.profile,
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

/// Search close to the peak only. A matching hillside far down the same
/// long climb says nothing about a particular ramp. Keep negative grades.
fn ground_grade(len: f64, peak: Window, height: impl Fn(f64) -> Option<f64>) -> Option<f64> {
    let width = GROUND_WINDOW_M.min(len);
    let a = (peak.at - GROUND_REACH_M - width * 0.5).clamp(0.0, len - width);
    let b = (peak.at + GROUND_REACH_M - width * 0.5).clamp(0.0, len - width);
    (0..=(b - a).ceil() as usize)
        .filter_map(|i| {
            let s = (a + i as f64).min(b);
            let grade = (height(s + width)? - height(s)?) / width;
            grade.is_finite().then_some(grade)
        })
        .min_by(|x, y| (x - peak.grade).abs().total_cmp(&(y - peak.grade).abs()))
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
            of.iter()
                .map(|s| s.to_m - s.from_m)
                .fold(0.0, std::ops::Add::add)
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

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::junction::fixtures::{Road, graph, t_junction};

    fn single(length: f64, class: RoadClass, grade: f64) -> RoadNetwork {
        let v = [[0.0, 0.0], [length, 0.0]];
        RoadNetwork::new(graph(
            &v,
            vec![Road::straight(&v, 0, 1, class, 5.0, move |s| {
                20.0 + s * grade
            })],
        ))
    }

    #[test]
    fn exact_limit_and_empty_summary() {
        let net = single(40.9, RoadClass::Residential, 0.30);
        assert!(find(&net, None).is_empty());
        assert_eq!(
            summary(&net, &[]),
            "ways steeper than 30 % as ridden: roads 0 stretches, 0 m; paths and tracks 0 stretches, 0 m"
        );
    }

    #[test]
    fn final_fraction_is_covered_and_short_edges_use_their_whole_length() {
        // The last 0.8 m of this connector climb by a metre.
        let found = stretches(7.8, |s| [if s > 7.0 { 1.0 } else { 0.0 }, 0.0]);
        assert_eq!(found.len(), 1);
        assert!((found[0].from - 4.8).abs() < 1e-8);
        assert_eq!(found[0].to, 7.8);
        assert_eq!(found[0].peak.grade, 1.0 / 3.0);
        let short = stretches(1.7, |s| [s * 0.4, s * 0.4]);
        assert_eq!(short.len(), 1);
        assert_eq!(short[0].from, 0.0);
        assert_eq!(short[0].to, 1.7);
        assert!((short[0].peak.grade - 0.4).abs() < 1e-8);
    }

    #[test]
    fn a_brief_high_surface_has_two_sides_over_a_level_profile() {
        // The crossing on Carretera Este. There is no climb in the
        // profile, but the ride briefly switches to another level.
        let found = stretches(42.0, |s| {
            [if (6.0..9.0).contains(&s) { 4.3 } else { 0.0 }, 0.0]
        });
        assert_eq!(found.len(), 2);
        assert!(found[0].peak.grade > 1.4 && found[1].peak.grade < -1.4);
        assert!(found.iter().all(|r| r.peak.profile == 0.0));
    }

    #[test]
    fn same_grade_up_and_down_is_compared_in_the_ridden_direction() {
        for slope in [0.41, -0.41] {
            let net = single(40.9, RoadClass::Path, slope);
            let found = find(&net, Some(&|[x, _]| Some(x * slope)));
            assert_eq!(found.len(), 1);
            let s = found[0];
            assert_eq!(s.reason, Reason::Ground);
            assert!((s.grade - slope).abs() < 1e-6);
            assert!((s.profile - slope).abs() < 1e-6);
            assert!(summary(&net, &found).contains("paths and tracks 1 stretches"));
            let opposite = find(&net, Some(&|[x, _]| Some(-x * slope)));
            assert_eq!(opposite[0].reason, Reason::Profile);
            assert!((opposite[0].ground.unwrap() + slope).abs() < 1e-6);
            assert_eq!(find(&net, None)[0].reason, Reason::NoGround);
            assert_eq!(find(&net, Some(&|_| None))[0].reason, Reason::NoGround);
        }
    }

    #[test]
    fn neither_a_distant_ramp_nor_a_far_steeper_hillside_explains_a_grade() {
        let peak = Window {
            at: 4.0,
            grade: 0.4,
            profile: 0.4,
        };
        assert_eq!(
            ground_grade(80., peak, |s| Some((s - 60.).max(0.) * 0.4)),
            Some(0.)
        );
        let net = single(40., RoadClass::Service, 0.4);
        assert_eq!(
            find(&net, Some(&|[x, _]| Some(x * 2.0)))[0].reason,
            Reason::Profile
        );
        assert_eq!(find(&net, Some(&|_| Some(f64::NAN)))[0].ground, None);
    }

    #[test]
    fn a_structure_keeps_its_label_without_dem() {
        let v = [[0.0, 0.0], [40.0, 0.0]];
        let mut g = graph(
            &v,
            vec![Road::straight(&v, 0, 1, RoadClass::Secondary, 5.0, |x| {
                x * 0.4
            })],
        );
        g.edges[0].tunnel = true;
        let net = RoadNetwork::new(g);
        assert_eq!(find(&net, None)[0].reason, Reason::Structure);
        assert_eq!(
            find(&net, Some(&|[x, _]| Some(x * 0.4)))[0].reason,
            Reason::Structure
        );
        let flat = RoadNetwork::new(t_junction(RoadClass::Secondary, 0., 0.));
        assert!(find(&flat, None).is_empty());
    }
}
