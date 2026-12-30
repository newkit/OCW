//! Where a road crosses over a tunnel close to its roof (spec 4.8.6 *A road
//! over a tunnel is whole*, v-next). The roof lies under the ground there or
//! there is none: a tube that stood out of the ground beside the road over
//! it ended as a bare vault across it, cut off under it, with what was left
//! of its portal in the air (Tenerife, `21315, -19371`, 2026-12-29). The
//! first metres behind a portal are left out of [`super::exposed_runs`], the
//! slope there comes down over the tube – not where a road lies on it.
//!
//! The world builder opens what is found here (the road is a deck over the
//! open cutting then) or lowers its roof to a box's; the build's check looks
//! for it again.

use std::collections::{HashMap, HashSet};

use super::{AxisSample, EXPOSED_TOL_M, LINING_M, ROOF_PROBES, STEP_M, Section, SectionKind};
use super::{BOX_ROOF_M, BOX_SLAB_M, CROWN_M, mouth::roofed};
use crate::graph::{PROFILE_STEP_M, RoadGraph};

/// A road this little over a tube's roof lies on it (m).
const NEAR_M: f64 = 2.0;
/// A way this far over the tunnel's road crosses over it (m).
const OVER_M: f64 = 2.2;
const CELL_M: f64 = 32.0;

/// A straight piece of a road in the open.
#[derive(Debug, Clone, Copy)]
struct Piece {
    a: [f64; 2],
    b: [f64; 2],
    ya: f64,
    yb: f64,
    half: f64,
    edge: u32,
}

/// The roads in the open near a graph's tunnels.
#[derive(Debug, Clone, Default)]
pub struct Crossings {
    cells: HashMap<[i32; 2], Vec<Piece>>,
}

/// The cells a line from `a` to `b` may run through.
fn cells(a: [f64; 2], b: [f64; 2], beside: f64) -> impl Iterator<Item = [i32; 2]> {
    let cell = |v: f64| (v / CELL_M).floor() as i32;
    let lo = [0, 1].map(|k| cell(a[k].min(b[k]) - beside));
    let hi = [0, 1].map(|k| cell(a[k].max(b[k]) + beside));
    (lo[0]..=hi[0]).flat_map(move |x| (lo[1]..=hi[1]).map(move |z| [x, z]))
}

/// The ends of `points`' pieces, no longer than a cell.
fn pieces(points: &[[f64; 2]], half: f64) -> impl Iterator<Item = ([f64; 2], [f64; 2])> {
    points.windows(2).flat_map(move |w| {
        let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
        let n = (d[0].hypot(d[1]) / CELL_M.min(8.0 * half)).ceil().max(1.0);
        let at = move |k: f64| [w[0][0] + d[0] * k / n, w[0][1] + d[1] * k / n];
        (0..n as usize).map(move |k| (at(k as f64), at(k as f64 + 1.0)))
    })
}

impl Crossings {
    /// Those of `g` near its tunnels, or near `tunnels` alone.
    pub fn new(g: &RoadGraph, tunnels: Option<&HashSet<u32>>) -> Self {
        let mut wanted = HashSet::new();
        for (i, e) in g.edges.iter().enumerate().filter(|(_, e)| e.tunnel) {
            if tunnels.is_none_or(|t| t.contains(&(i as u32))) {
                let half = super::half_width(e.width_m);
                wanted.extend(pieces(&e.points, half).flat_map(|(a, b)| cells(a, b, half)));
            }
        }
        let mut out = Self::default();
        for (i, e) in g.edges.iter().enumerate() {
            if e.tunnel || e.profile.is_empty() || e.points.len() < 2 || wanted.is_empty() {
                continue;
            }
            let half = e.width_m / 2.0;
            let here = |w: &[[f64; 2]]| cells(w[0], w[1], half).any(|c| wanted.contains(&c));
            if !e.points.windows(2).any(here) {
                continue;
            }
            let len = e.length_m();
            let n = (len / PROFILE_STEP_M).ceil().max(1.0) as usize;
            let at = |k: usize| {
                let s = len * k as f64 / n as f64;
                (super::point_dir(&e.points, s).0, e.height_at(s))
            };
            for k in 0..n {
                let ((a, Some(ya)), (b, Some(yb))) = (at(k), at(k + 1)) else {
                    continue;
                };
                let edge = i as u32;
                let piece = Piece {
                    a,
                    b,
                    ya,
                    yb,
                    half,
                    edge,
                };
                for c in cells(a, b, half).filter(|c| wanted.contains(c)) {
                    out.cells.entry(c).or_default().push(piece);
                }
            }
        }
        out
    }

    /// The road that lies on a tunnel's roof, `top` metres over its road, at
    /// `x`: the lowest there, with its height.
    pub fn over(&self, x: &AxisSample, top: f64) -> Option<(u32, f64)> {
        let mut best: Option<(u32, f64)> = None;
        for q in ROOF_PROBES.map(|k| x.at(k * x.half)) {
            let cell = q.map(|v| (v / CELL_M).floor() as i32);
            for p in self.cells.get(&cell).into_iter().flatten() {
                let d = [p.b[0] - p.a[0], p.b[1] - p.a[1]];
                let l2 = (d[0] * d[0] + d[1] * d[1]).max(1e-9);
                let t = ((q[0] - p.a[0]) * d[0] + (q[1] - p.a[1]) * d[1]) / l2;
                let t = t.clamp(0.0, 1.0);
                let off = (p.a[0] + d[0] * t - q[0]).hypot(p.a[1] + d[1] * t - q[1]);
                let y = p.ya + (p.yb - p.ya) * t;
                let up = y - x.road_y;
                if off <= p.half + STEP_M / 2.0
                    && up > OVER_M
                    && up < top + NEAR_M
                    && best.is_none_or(|b| y < b.1)
                {
                    best = Some((p.edge, y));
                }
            }
        }
        best
    }
}

/// A stretch of a tunnel whose roof stands out of the ground where a road
/// crosses over it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bare {
    pub from: f64,
    pub to: f64,
    /// How far out of the ground at most (m), and where.
    pub by_m: f64,
    pub at: [f64; 3],
    /// The road over it.
    pub under: u32,
}

/// The stretches of a tunnel (`samples`, `sections`) that stand bare under a
/// road of `ways`: from where the roof comes out of the ground to where it
/// goes in again, if a road lies on any of it.
pub fn bare(samples: &[AxisSample], sections: &[Section], ways: &Crossings) -> Vec<Bare> {
    let mut out = Vec::new();
    for k in sections.iter().filter(|k| roofed(k.kind)) {
        let top = match k.kind {
            SectionKind::Box => BOX_ROOF_M + BOX_SLAB_M,
            _ => CROWN_M + LINING_M,
        };
        let inside: Vec<&AxisSample> = (samples.iter())
            .filter(|x| x.s >= k.from && x.s <= k.to)
            .collect();
        let bare = |x: &&AxisSample| -x.cover_for(k.kind) > EXPOSED_TOL_M;
        for run in inside.chunk_by(|a, b| bare(a) == bare(b)) {
            if !bare(&run[0]) {
                continue;
            }
            let Some((under, _)) = run.iter().find_map(|x| ways.over(x, top)) else {
                continue;
            };
            let by = |x: &AxisSample| -x.cover_for(k.kind);
            let worst = run.iter().max_by(|a, b| by(a).total_cmp(&by(b)));
            out.extend(worst.map(|w| Bare {
                from: run[0].s,
                to: run[run.len() - 1].s,
                by_m: by(w),
                at: [w.p[0], w.road_y + top, w.p[1]],
                under,
            }));
        }
    }
    out
}

#[cfg(test)]
mod tests;
