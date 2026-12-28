//! Gradient fidelity (realism plan P11, for its question Q14): how far the
//! built road profiles flatten the climbs of the elevation data. Measures
//! only – nothing here changes a road.
//!
//! Every height is compared along the same line, every 5 m: the raw DEM,
//! the heights after each step of the profile stage
//! ([`crate::profile::Trace`]), the built profile, and what other rules
//! would give. The measure is the grade over a window (50, 100 or 200 m):
//!
//! - a **climb** ([`climb`]) is a line from its foot to its top: length,
//!   height gain, average grade, its steepest window in each height;
//! - a **ramp** ([`ramps`]) is the steepest window of its neighbourhood in
//!   the raw DEM ([`RAMP_GRADE`] or more); ramps of one road never overlap.
//!   A height's grade there is its steepest window of the same direction
//!   whose start is within [`SLACK_M`]: no more, or a ramp on a steady climb
//!   would be compared with a steeper one beside it. It is a **short** one
//!   where it is [`SHORT_BY`] steeper than the [`AROUND_M`] around it.
//!
//! **What the raw DEM is worth** at a window ([`Trust`]): a window touching
//! a bridge, a tunnel, a detected span or a crossing over or under another
//! road says nothing about the road (the DEM shows the valley, the hill or
//! the other road), nor does one read from the coarse fallback model. Near
//! its ends the DEM's height is uncertain by two things: where the ground
//! falls across the mapped centreline, a line [`OSM_OFFSET_M`] and half a DEM
//! cell off the real one reads the slope beside the road (cuttings, retaining
//! walls, hillsides); and a dip or bump shorter than any road's vertical curve (a
//! gully, a wall, a hedge) is not the road. The window is doubtful when the
//! two could be more than [`MAX_ERROR`] of its grade.

use ocw_world::graph::{PROFILE_STEP_M, RoadClass, RoadGraph};

use crate::dem::Dem;
use crate::profile::{SteepSigma, sample_along};
use crate::projection::Projection;

/// The window lengths measured (m).
pub const WINDOWS_M: [f64; 3] = [50.0, 100.0, 200.0];
/// A raw window this steep is a ramp.
pub const RAMP_GRADE: f64 = 0.08;
/// How far a height's own steepest window may lie from the raw one (m).
pub const SLACK_M: f64 = 10.0;
/// A ramp this much steeper than the road around it is a short one …
pub const SHORT_BY: f64 = 0.03;
/// … over this length (m; the ramp in its middle).
pub const AROUND_M: f64 = 300.0;
/// How far a mapped centreline may lie beside the real one (m); half a cell
/// of the DEM comes on top, as a coarse grid blurs the road's edge.
pub const OSM_OFFSET_M: f64 = 2.5;
/// The error of a window's raw grade that makes it doubtful, over 100 m
/// (over other lengths in proportion: the same height error).
pub const MAX_ERROR: f64 = 0.01;
/// The uncertain height of a window's end is taken over this far to both
/// sides (m) …
const END_M: f64 = 10.0;
/// … and what is shorter than this radius (sigma, m) is no road.
const BUMP_SIGMA_M: f64 = 7.5;
/// Windows within this of a bridge, tunnel or crossing are left out (m):
/// abutments and portal cuttings.
pub const STRUCTURE_MARGIN_M: f64 = 15.0;

/// The option (b) of Q14 with the radius `sigma_m`.
pub fn option_b(sigma_m: f64) -> SteepSigma {
    SteepSigma {
        from_grade: 0.08,
        sigma_m,
    }
}

/// The grade limits before 2026-12-20 (15 / 20 / 25 % by class): builds of
/// that day's morning and older were made with them.
pub fn old_grade_limit(class: RoadClass) -> Option<f64> {
    Some(match class {
        RoadClass::Trunk | RoadClass::Primary | RoadClass::Secondary => 0.15,
        RoadClass::Tertiary
        | RoadClass::Unclassified
        | RoadClass::Residential
        | RoadClass::Cycleway => 0.20,
        RoadClass::Service | RoadClass::Track | RoadClass::Path => 0.25,
    })
}

/// Heights per edge every [`PROFILE_STEP_M`], as `Edge::profile`.
pub type Field = Vec<Vec<f64>>;

/// What the DEM is worth at one profile sample.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Ground {
    /// How much higher or lower the ground is where the road may really be
    /// (m; [`OSM_OFFSET_M`] + half a cell to the worse side).
    pub side_m: f32,
    /// Not read from the region's own terrain model (the coarse fallback).
    pub coarse: bool,
    /// On or near a bridge, tunnel, detected span or crossing.
    pub structure: bool,
}

/// The stretches (edge, from, to) of the crossings over and under other
/// roads.
pub fn crossing_spans(graph: &RoadGraph) -> Vec<(usize, f64, f64)> {
    crate::plan_check::plan_crossings(graph)
        .iter()
        .flat_map(|c| {
            let [a, b] = c.edges;
            [(a, b), (b, a)].map(|((e, s), (other, _))| {
                let half = graph.edges[other].width_m / 2.0;
                (e, s - half, s + half)
            })
        })
        .collect()
}

/// [`Ground`] at every sample of every edge; `spans`: detected bridge spans
/// and [`crossing_spans`] as (edge, from, to).
pub fn ground(
    graph: &RoadGraph,
    dem: &Dem,
    proj: &Projection,
    spans: &[(usize, f64, f64)],
) -> Vec<Vec<Ground>> {
    let height = |p: [f64; 2]| {
        let (lat, lon) = proj.unproject(p);
        dem.elevation(lat, lon)
    };
    let offset = OSM_OFFSET_M + dem.grids.first().map_or(0.0, |g| g.cell / 2.0);
    let mut by_edge: std::collections::HashMap<usize, Vec<(f64, f64)>> = Default::default();
    for &(e, a, b) in spans {
        by_edge.entry(e).or_default().push((a, b));
    }
    let edges: Vec<usize> = (0..graph.edges.len()).collect();
    crate::par::map(&edges, crate::par::threads(), |&i| {
        let e = &graph.edges[i];
        let samples = sample_along(&e.points, PROFILE_STEP_M, false);
        let spans = by_edge.get(&i).map_or(&[][..], Vec::as_slice);
        (0..samples.len())
            .map(|k| {
                let (p, s) = samples[k];
                let a = samples[k.saturating_sub(1)].0;
                let b = samples[(k + 1).min(samples.len() - 1)].0;
                let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
                let l = dx.hypot(dz).max(1e-9);
                let side = |o: f64| height([p[0] - dz / l * o, p[1] + dx / l * o]);
                let step = |o: f64| match (height(p), side(o)) {
                    (Some(h), Some(q)) => (h - q).abs(),
                    _ => 0.0,
                };
                let (lat, lon) = proj.unproject(p);
                Ground {
                    side_m: step(offset).max(step(-offset)) as f32,
                    coarse: dem.source_at(lat, lon) >= dem.grids.len(),
                    structure: e.bridge
                        || e.tunnel
                        || spans.iter().any(|&(a, b)| {
                            s >= a - STRUCTURE_MARGIN_M && s <= b + STRUCTURE_MARGIN_M
                        }),
                }
            })
            .collect()
    })
}

/// How far a raw window can be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    Good,
    /// The centreline may read the slope beside the road.
    Doubtful,
    /// A bridge, tunnel, detected span or crossing in it: no road surface in
    /// the DEM.
    Structure,
    /// Read from the coarse fallback model.
    Coarse,
}

impl Trust {
    pub fn name(self) -> &'static str {
        match self {
            Self::Good => "good",
            Self::Doubtful => "doubtful",
            Self::Structure => "structure",
            Self::Coarse => "coarse",
        }
    }
}

/// A road line sampled every [`PROFILE_STEP_M`] across its edges.
#[derive(Debug, Clone)]
pub struct Line {
    /// (edge, along its direction).
    pub parts: Vec<(usize, bool)>,
    /// Per sample: the part and the distance from its edge's `from` end.
    at: Vec<(usize, f64)>,
    pub length_m: f64,
}

impl Line {
    pub fn new(graph: &RoadGraph, parts: Vec<(usize, bool)>) -> Self {
        let mut at = Vec::new();
        let (mut start, mut next) = (0.0, 0.0);
        for (k, &(e, fwd)) in parts.iter().enumerate() {
            let len = graph.edges[e].length_m();
            while next < start + len {
                let s = next - start;
                at.push((k, if fwd { s } else { len - s }));
                next += PROFILE_STEP_M;
            }
            start += len;
        }
        Self {
            parts,
            at,
            length_m: start,
        }
    }

    pub fn len(&self) -> usize {
        self.at.len()
    }

    pub fn is_empty(&self) -> bool {
        self.at.is_empty()
    }

    /// The edge under sample `i` and the distance from its `from` end.
    pub fn place(&self, i: usize) -> (usize, f64) {
        let (k, s) = self.at[i];
        (self.parts[k].0, s)
    }

    /// The heights of `field` along the line.
    pub fn heights(&self, graph: &RoadGraph, field: &Field) -> Vec<f64> {
        let lens: Vec<f64> = self.lengths(graph);
        self.at
            .iter()
            .map(|&(k, s)| at(&field[self.parts[k].0], lens[k], s))
            .collect()
    }

    fn lengths(&self, graph: &RoadGraph) -> Vec<f64> {
        self.parts
            .iter()
            .map(|&(e, _)| graph.edges[e].length_m())
            .collect()
    }

    /// The ground along the line. Bridge and tunnel edges mark their
    /// neighbours' samples within [`STRUCTURE_MARGIN_M`] too.
    pub fn ground(&self, ground: &[Vec<Ground>]) -> Vec<Ground> {
        let mut out: Vec<Ground> = self
            .at
            .iter()
            .map(|&(k, s)| {
                let g = &ground[self.parts[k].0];
                g[((s / PROFILE_STEP_M).round() as usize).min(g.len() - 1)]
            })
            .collect();
        let m = (STRUCTURE_MARGIN_M / PROFILE_STEP_M) as usize;
        let on: Vec<bool> = out.iter().map(|g| g.structure).collect();
        for (i, g) in out.iter_mut().enumerate() {
            g.structure = on[i.saturating_sub(m)..(i + m + 1).min(on.len())]
                .iter()
                .any(|&s| s);
        }
        out
    }
}

/// The height of a profile of an edge of length `len` at `s`.
fn at(p: &[f64], len: f64, s: f64) -> f64 {
    let i = ((s / PROFILE_STEP_M).floor() as usize).min(p.len() - 1);
    if i + 1 >= p.len() {
        return p[p.len() - 1];
    }
    let seg = (len - i as f64 * PROFILE_STEP_M).clamp(1e-9, PROFILE_STEP_M);
    p[i] + (p[i + 1] - p[i]) * ((s - i as f64 * PROFILE_STEP_M) / seg).clamp(0.0, 1.0)
}

/// The grades of every window of `n` samples, by its first sample.
pub fn grades(h: &[f64], n: usize) -> Vec<f64> {
    (0..h.len().saturating_sub(n))
        .map(|i| (h[i + n] - h[i]) / (n as f64 * PROFILE_STEP_M))
        .collect()
}

/// How uncertain the raw height of a road is at each sample (m), from the
/// ground's fall across it and the bumps too short for a road.
pub fn height_error(raw: &[f64], ground: &[Ground]) -> Vec<f64> {
    let even = crate::profile::gaussian(raw, BUMP_SIGMA_M / PROFILE_STEP_M);
    let k = (END_M / PROFILE_STEP_M) as usize;
    (0..raw.len())
        .map(|i| {
            let near = i.saturating_sub(k)..(i + k + 1).min(raw.len());
            let worst = |f: &dyn Fn(usize) -> f64| near.clone().map(f).fold(0.0, f64::max);
            let side = worst(&|i| f64::from(ground[i].side_m));
            let bump = worst(&|i| (raw[i] - even[i]).abs());
            side.hypot(bump)
        })
        .collect()
}

/// The error of the raw grade of the window of `n` samples at `i`, from the
/// heights' at its ends ([`height_error`]).
pub fn grade_error(error: &[f64], i: usize, n: usize) -> f64 {
    error[i].hypot(error[i + n]) / (n as f64 * PROFILE_STEP_M)
}

/// [`Trust`] of every window of `n` samples, by its first sample.
pub fn trusts(raw: &[f64], ground: &[Ground], n: usize) -> Vec<Trust> {
    let error = height_error(raw, ground);
    (0..raw.len().saturating_sub(n))
        .map(|i| trust(ground, &error, i, n))
        .collect()
}

fn trust(ground: &[Ground], error: &[f64], i: usize, n: usize) -> Trust {
    let w = &ground[i..=i + n];
    if w.iter().any(|g| g.structure) {
        Trust::Structure
    } else if w.iter().any(|g| g.coarse) {
        Trust::Coarse
    } else if grade_error(error, i, n) > MAX_ERROR * 100.0 / (n as f64 * PROFILE_STEP_M) {
        Trust::Doubtful
    } else {
        Trust::Good
    }
}

/// The steepest grade of `g` in the direction `sign` with its start within
/// [`SLACK_M`] of window `i`.
fn near(g: &[f64], i: usize, sign: f64) -> f64 {
    let k = (SLACK_M / PROFILE_STEP_M) as usize;
    g[i.saturating_sub(k)..(i + k + 1).min(g.len())]
        .iter()
        .map(|&x| x * sign)
        .fold(f64::NEG_INFINITY, f64::max)
}

/// A steep window of the raw DEM and the grades of the other heights there.
#[derive(Debug, Clone, PartialEq)]
pub struct Ramp {
    /// The first sample of the window on its line.
    pub at: usize,
    pub trust: Trust,
    /// The raw grade (positive: up or down, its size).
    pub raw: f64,
    /// Its error if the centreline is off ([`grade_error`]).
    pub error: f64,
    /// The raw grade in its direction over [`AROUND_M`] around it.
    pub around: f64,
    /// Per height, the steepest window in the same direction nearby.
    pub grades: Vec<f64>,
}

/// The ramps of a line over windows of `window_m`: the steepest raw
/// windows, none overlapping another, the trusted ones chosen first (a
/// false ramp never hides a real one beside it).
pub fn ramps(raw: &[f64], heights: &[Vec<f64>], ground: &[Ground], window_m: f64) -> Vec<Ramp> {
    let n = (window_m / PROFILE_STEP_M).round() as usize;
    let g = grades(raw, n);
    let error = height_error(raw, ground);
    let around = ((AROUND_M - window_m).max(0.0) / 2.0 / PROFILE_STEP_M).round() as usize;
    let others: Vec<Vec<f64>> = heights.iter().map(|h| grades(h, n)).collect();
    let mut steep: Vec<(Trust, usize)> = (0..g.len())
        .filter(|&i| g[i].abs() >= RAMP_GRADE)
        .map(|i| (trust(ground, &error, i, n), i))
        .collect();
    let order = |t: Trust| match t {
        Trust::Good => 0,
        Trust::Doubtful => 1,
        Trust::Coarse => 2,
        Trust::Structure => 3,
    };
    steep.sort_by(|a, b| {
        order(a.0)
            .cmp(&order(b.0))
            .then(g[b.1].abs().total_cmp(&g[a.1].abs()))
            .then(a.1.cmp(&b.1))
    });
    let mut taken = vec![false; g.len() + n];
    let mut out = Vec::new();
    for (t, i) in steep {
        if taken[i..i + n].iter().any(|&t| t) {
            continue;
        }
        taken[i..i + n].fill(true);
        let (a, b) = (
            i.saturating_sub(around),
            (i + n + around).min(raw.len() - 1),
        );
        out.push(Ramp {
            at: i,
            trust: t,
            raw: g[i].abs(),
            error: grade_error(&error, i, n),
            around: (raw[b] - raw[a]) * g[i].signum() / ((b - a) as f64 * PROFILE_STEP_M),
            grades: others.iter().map(|o| near(o, i, g[i].signum())).collect(),
        });
    }
    out.sort_by_key(|r| r.at);
    out
}

/// The steepest uphill windows of a climb.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Steepest {
    pub window_m: f64,
    /// The raw DEM's, whatever it is worth (structures left out).
    pub raw_any: f64,
    /// The raw DEM's among its trusted windows, where it starts (sample)
    /// and its error; `None`: no trusted window.
    pub raw: Option<(f64, usize, f64)>,
    /// Per height the steepest window of the whole climb …
    pub max: Vec<f64>,
    /// … and near the raw one's place.
    pub there: Vec<f64>,
}

/// What [`climb`] measures.
#[derive(Debug, Clone, PartialEq)]
pub struct Climb {
    pub length_m: f64,
    /// Foot to top, in the raw DEM and per height.
    pub gain_raw: f64,
    pub gain: Vec<f64>,
    pub steepest: Vec<Steepest>,
    /// The share of its 100 m windows per trust: good, doubtful, structure,
    /// coarse.
    pub trust: [f64; 4],
}

/// Measures a climb ridden from the line's start to its end.
pub fn climb(raw: &[f64], heights: &[Vec<f64>], ground: &[Ground]) -> Climb {
    let error = height_error(raw, ground);
    let gain = |h: &[f64]| h.last().copied().unwrap_or(0.0) - h.first().copied().unwrap_or(0.0);
    let steepest = WINDOWS_M
        .iter()
        .map(|&window_m| {
            let n = (window_m / PROFILE_STEP_M).round() as usize;
            let g = grades(raw, n);
            let trusts: Vec<Trust> = (0..g.len()).map(|i| trust(ground, &error, i, n)).collect();
            let max_where = |g: &[f64], ok: &dyn Fn(Trust) -> bool| {
                (0..g.len())
                    .filter(|&i| ok(trusts[i]))
                    .max_by(|&a, &b| g[a].total_cmp(&g[b]))
            };
            let on_ground = |t: Trust| t != Trust::Structure;
            let best = max_where(&g, &|t| t == Trust::Good);
            let others: Vec<Vec<f64>> = heights.iter().map(|h| grades(h, n)).collect();
            Steepest {
                window_m,
                raw_any: max_where(&g, &on_ground).map_or(0.0, |i| g[i]),
                raw: best.map(|i| (g[i], i, grade_error(&error, i, n))),
                max: others
                    .iter()
                    .map(|o| max_where(o, &on_ground).map_or(0.0, |i| o[i]))
                    .collect(),
                there: others
                    .iter()
                    .map(|o| best.map_or(0.0, |i| near(o, i, 1.0)))
                    .collect(),
            }
        })
        .collect();
    let n = (100.0 / PROFILE_STEP_M) as usize;
    let windows = raw.len().saturating_sub(n);
    let mut shares = [0.0; 4];
    for i in 0..windows {
        let k = match trust(ground, &error, i, n) {
            Trust::Good => 0,
            Trust::Doubtful => 1,
            Trust::Structure => 2,
            Trust::Coarse => 3,
        };
        shares[k] += 1.0 / windows as f64;
    }
    Climb {
        length_m: raw.len().saturating_sub(1) as f64 * PROFILE_STEP_M,
        gain_raw: gain(raw),
        gain: heights.iter().map(|h| gain(h)).collect(),
        steepest,
        trust: shares,
    }
}

/// The climbs of a height line of at least `gain_m` without a descent of
/// more than `dip_m` in between: (foot, top) samples; a foot after its top
/// is a climb ridden the other way.
pub fn find_climbs(h: &[f64], gain_m: f64, dip_m: f64) -> Vec<(usize, usize)> {
    let up = |h: &[f64]| {
        let mut out = Vec::new();
        let (mut lo, mut hi) = (0, 0);
        for i in 0..h.len() {
            if h[i] > h[hi] {
                hi = i;
            }
            if h[i] < h[hi] - dip_m || h[i] < h[lo] || i + 1 == h.len() {
                if h[hi] - h[lo] >= gain_m {
                    out.push((lo, hi));
                }
                if h[i] < h[hi] - dip_m || h[i] < h[lo] {
                    (lo, hi) = (i, i);
                }
            }
        }
        out
    };
    let mut out = up(h);
    let back: Vec<f64> = h.iter().rev().copied().collect();
    let last = h.len().saturating_sub(1);
    out.extend(up(&back).into_iter().map(|(a, b)| (last - a, last - b)));
    out
}

/// The road line through `via` (points in local metres): the shortest way
/// between each pair of nearest junctions, by far on the bigger roads (a
/// climb is a pass road, not the steep streets that cut its bends).
pub fn line_through(graph: &RoadGraph, via: &[[f64; 2]]) -> Option<Line> {
    let mut on_road = vec![false; graph.vertices.len()];
    for e in graph
        .edges
        .iter()
        .filter(|e| e.class <= RoadClass::Residential)
    {
        on_road[e.from.0 as usize] = true;
        on_road[e.to.0 as usize] = true;
    }
    let nearest = |p: [f64; 2]| {
        let d = |v: &[f64; 2]| (v[0] - p[0]).hypot(v[1] - p[1]);
        (0..graph.vertices.len())
            .filter(|&v| on_road[v])
            .min_by(|&a, &b| d(&graph.vertices[a]).total_cmp(&d(&graph.vertices[b])))
            .map(|v| ocw_world::graph::VertexId(v as u32))
    };
    let mut parts = Vec::new();
    for w in via.windows(2) {
        parts.extend(graph.shortest_path(nearest(w[0])?, nearest(w[1])?, |e| {
            e.length_m()
                * match e.class {
                    RoadClass::Trunk
                    | RoadClass::Primary
                    | RoadClass::Secondary
                    | RoadClass::Tertiary => 1.0,
                    RoadClass::Unclassified => 3.0,
                    RoadClass::Residential => 5.0,
                    _ => 10.0,
                }
        })?);
    }
    (!parts.is_empty()).then(|| Line::new(graph, parts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dem::GridTile;
    use crate::profile::{Rules, Trace, add_profiles, add_profiles_by};
    use ocw_world::junction::fixtures::{Road, graph};

    /// A flat ground's marks.
    fn flat(n: usize) -> Vec<Ground> {
        vec![Ground::default(); n]
    }

    /// Heights every 5 m: 4 % with a pitch of `pitch` over `len_m` from
    /// 1000 m on.
    fn pitched(pitch: f64, len_m: f64) -> Vec<f64> {
        let mut h = vec![0.0];
        for i in 0..400 {
            let s = i as f64 * 5.0;
            let g = if (1000.0..1000.0 + len_m).contains(&s) {
                pitch
            } else {
                0.04
            };
            h.push(h[i] + g * 5.0);
        }
        h
    }

    #[test]
    fn a_ramp_is_found_once_with_its_grade_and_what_is_left_of_it() {
        let raw = pitched(0.18, 100.0);
        let r = ramps(
            &raw,
            &[raw.clone(), pitched(0.14, 100.0)],
            &flat(401),
            100.0,
        );
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!((r[0].at, r[0].trust), (200, Trust::Good));
        // 18 % in the middle of 300 m at 4 %.
        assert!((r[0].around - 0.26 / 3.0).abs() < 1e-9);
        assert!((r[0].raw - 0.18).abs() < 1e-9);
        assert!((r[0].grades[0] - 0.18).abs() < 1e-9);
        assert!((r[0].grades[1] - 0.14).abs() < 1e-9);
        // The same road ridden down: the same ramp.
        let down: Vec<f64> = raw.iter().rev().copied().collect();
        let d = ramps(&down, std::slice::from_ref(&down), &flat(401), 100.0);
        assert_eq!(d.len(), 1);
        assert!((d[0].raw - 0.18).abs() < 1e-9 && (d[0].grades[0] - 0.18).abs() < 1e-9);
    }

    #[test]
    fn a_ramp_moved_a_little_is_not_flattened() {
        let raw = pitched(0.18, 100.0);
        let mut moved = vec![0.0; 2];
        moved.extend_from_slice(&raw[..399]);
        let r = ramps(&raw, &[moved], &flat(401), 100.0);
        assert!((r[0].grades[0] - 0.18).abs() < 1e-9, "{r:?}");
    }

    #[test]
    fn bridges_and_side_slopes_are_marked_and_never_hide_a_real_ramp() {
        let raw = pitched(0.18, 200.0);
        let mut g = flat(401);
        g[205].structure = true;
        // Windows free of the bridge remain on the second half.
        let r = ramps(&raw, std::slice::from_ref(&raw), &g, 100.0);
        assert_eq!(r[r.len() - 1].trust, Trust::Good);
        assert!(r.iter().all(|r| r.at > 205 || r.trust == Trust::Structure));
        // 1 m across the road at both ends: 1.4 m over 100 m.
        let g = vec![
            Ground {
                side_m: 1.0,
                ..Default::default()
            };
            401
        ];
        let r = ramps(&raw, std::slice::from_ref(&raw), &g, 100.0);
        assert!(r.iter().all(|r| r.trust == Trust::Doubtful), "{r:?}");
        // … and the kinks of the pitch, which no real road has so sharp.
        assert!((0.0141..0.016).contains(&r[0].error), "{}", r[0].error);
        // Over 200 m the same height error is half the grade, still doubtful.
        let r = ramps(&raw, std::slice::from_ref(&raw), &g, 200.0);
        assert_eq!(r[0].trust, Trust::Doubtful);
    }

    /// TF-24 at Montaña Grande: the line dips 2 m into a gully that the road
    /// crosses on a culvert, and the climb out of it reads as a ramp.
    #[test]
    fn a_climb_out_of_a_gully_is_doubtful() {
        let mut raw = pitched(0.08, 100.0);
        raw[199] -= 1.0;
        raw[200] -= 2.0;
        raw[201] -= 1.0;
        let r = ramps(&raw, std::slice::from_ref(&raw), &flat(401), 100.0);
        assert!(r.iter().all(|r| r.at != 200 || r.trust == Trust::Doubtful));
        assert!(r.iter().any(|r| r.trust == Trust::Doubtful), "{r:?}");
    }

    #[test]
    fn climbs_are_found_in_both_directions() {
        let mut h: Vec<f64> = (0..=100).map(f64::from).collect();
        h.extend((0..100).rev().map(f64::from));
        h[50] -= 3.0; // a dip that does not end the climb
        assert_eq!(find_climbs(&h, 90.0, 10.0), vec![(0, 100), (200, 100)]);
        assert!(find_climbs(&h, 150.0, 10.0).is_empty());
    }

    /// The whole measurement on a synthetic ramp: a 5 m DEM climbing 4 %
    /// with 100 m at 18 % under a main road, two ways, one of them mapped
    /// downhill. The build's rules flatten it by the Gaussian (and nothing
    /// else does), option (b) keeps more of it, and the default rules are
    /// exactly the build's.
    #[test]
    fn the_smoothing_flattens_a_synthetic_ramp_and_option_b_less() {
        let profile = pitched(0.18, 100.0);
        let crs = crate::crs::Crs::UtmNorth(32);
        let proj = Projection::local(48.6, 8.2);
        let origin = crs.forward(48.6, 8.2);
        // The road runs east from the origin; heights by the grid's easting
        // (the frames turn against each other by under a degree here).
        let (nx, ny, cell) = (800usize, 800usize, 5.0);
        let x0 = (origin[0] / 4000.0).floor() * 4000.0;
        let y0 = (origin[1] / 4000.0).ceil() * 4000.0;
        let data: Vec<f32> = (0..nx * ny)
            .map(|k| {
                let east = x0 + ((k % nx) as f64 + 0.5) * cell - origin[0];
                let s = east.clamp(0.0, 2000.0) / 5.0;
                let i = (s.floor() as usize).min(399);
                (500.0 + profile[i] + (profile[i + 1] - profile[i]) * (s - i as f64)) as f32
            })
            .collect();
        let mut dem = Dem::default();
        dem.add_grid(GridTile {
            crs,
            cell,
            x0,
            y0,
            nx,
            ny,
            data,
        })
        .unwrap();
        dem.finish();
        let v = [[320.0, 0.0], [1000.0, 0.0], [1650.0, 0.0]];
        let mut g = graph(
            &v,
            vec![
                Road::straight(&v, 0, 1, RoadClass::Primary, 7.5, |_| 0.0),
                Road::straight(&v, 2, 1, RoadClass::Primary, 7.5, |_| 0.0),
            ],
        );
        let mut same = g.clone();
        let mut b = g.clone();
        let mut trace = Trace::default();
        add_profiles(&mut same, &dem, &proj);
        add_profiles_by(&mut g, &dem, &proj, &Rules::default(), Some(&mut trace));
        let rules = Rules {
            steep: Some(option_b(20.0)),
            ..Rules::default()
        };
        add_profiles_by(&mut b, &dem, &proj, &rules, None);
        for (a, b) in g.edges.iter().zip(&same.edges) {
            assert_eq!(a.profile, b.profile);
        }
        let field =
            |g: &RoadGraph| -> Field { g.edges.iter().map(|e| e.profile.clone()).collect() };
        let line = Line::new(&g, vec![(0, true), (1, false)]);
        let marks = line.ground(&ground(&g, &dem, &proj, &[]));
        assert!(marks.iter().all(|m| m.side_m < 0.1 && !m.structure));
        let steps = [
            &trace.raw,
            &trace.median,
            &trace.gaussian,
            &trace.ends,
            &trace.capped,
            &trace.eased,
            &field(&g),
            &field(&b),
        ]
        .map(|f| line.heights(&g, f));
        // Marks aside (the DEM's edge is feathered into nothing here).
        let c = climb(&steps[0], &steps[1..], &flat(line.len()));
        let hundred = &c.steepest[1];
        let raw = hundred.raw.unwrap().0;
        assert!((raw - 0.18).abs() < 0.004, "raw {raw}");
        let [median, gauss, ends, capped, eased, built, b20] = hundred.max[..] else {
            panic!("{hundred:?}");
        };
        assert!((median - raw).abs() < 0.004, "median {median}");
        // A 100 m pitch 14 points above its road through sigma 50 m keeps
        // 61 % over those 100 m: 4 + 14 * 0.61 = 12.5 %.
        assert!((0.12..0.135).contains(&gauss), "Gaussian {gauss}");
        assert!((ends - gauss).abs() < 1e-3, "the ends are far away: {ends}");
        assert!((capped - ends).abs() < 1e-9, "the 30 % cap does not act");
        assert!(eased < gauss && eased > gauss - 0.015, "eased {eased}");
        assert!((built - eased).abs() < 2e-3, "built {built}");
        assert!(b20 > built + 0.02 && b20 < raw, "option (b) {b20}");
        // The Gaussian repeats a road's last height beyond its ends, so a
        // climb loses 0.4 sigma x grade at each: 0.8 m here.
        let lost = c.gain_raw - c.gain[5];
        assert!((1.2..2.0).contains(&lost), "{c:?}");
    }

    #[test]
    fn a_line_follows_its_edges_both_ways() {
        let v = [[0.0, 0.0], [103.0, 0.0], [210.0, 0.0]];
        let g = graph(
            &v,
            vec![
                Road::straight(&v, 0, 1, RoadClass::Residential, 5.0, |s| s),
                Road::straight(&v, 2, 1, RoadClass::Residential, 5.0, |s| 210.0 - s),
            ],
        );
        let field: Field = g.edges.iter().map(|e| e.profile.clone()).collect();
        let l = line_through(&g, &[[0.0, 1.0], [210.0, 1.0]]).unwrap();
        assert_eq!(l.parts, vec![(0, true), (1, false)]);
        for (i, h) in l.heights(&g, &field).iter().enumerate() {
            assert!((h - i as f64 * 5.0).abs() < 1e-6, "{i}: {h}");
        }
    }
}
