//! The wear's frame on a junction surface (spec 4.6 *Wear on junction
//! surfaces*): the grass between a track's wheel ruts, the ruts of
//! unpaved roads and the tyre tracks of asphalt are drawn from the road
//! mesh's across coordinate – the distance from the road's centre line.
//! A junction surface has no single centre line: its texture coordinates
//! ([`Patch::uv`]) are the main arm's strip frame continued straight
//! across the patch, so on a fork or a bend inside the patch (mouths lie
//! up to 25 m, a fork's 40 m out) the grass ran on straight while the
//! track curved away under it, and ended at the road's edge.
//!
//! The rule: on a junction surface whose road paints no lines (tracks,
//! unpaved roads, every surface without a through road) each point takes
//! the frame of the **nearest arm's centre line** ([`Arm::path`]: from the
//! vertex along the edge to the mouth) – across the signed distance from
//! that line, along its arc length, both meeting the arm's strip at its
//! mouth row exactly. A through road's two arms (or the two arms of a way
//! split) are one line, in the main arm's orientation. Where the lines of
//! two roads come together (round the vertex, in a fork's gore) there is
//! no one road to wear: the wear **fades out** ([`WearFrame::weight`]), by
//! how much nearer the point lies to its own road's line than to the next
//! road's – gone below [`FADE_FROM_M`], full beyond [`FADE_TO_M`] – and
//! comes back in full over the last [`MOUTH_RAMP_M`] before each mouth
//! row, where the strip goes on with its wear.

use super::{P2, Patch, add, dot, mul, norm, side_pos, sub, unit};

/// The wear is gone where a point lies less than this much nearer to its
/// own road's centre line than to the next road's (m).
pub const FADE_FROM_M: f64 = 0.3;
/// … and full from this much (m).
pub const FADE_TO_M: f64 = 1.8;
/// The wear comes back in full over this many metres before an arm's
/// mouth row (m): it meets the strip there without a step, also where a
/// mouth lies close to the next road.
pub const MOUTH_RAMP_M: f64 = 1.5;

/// One arm's centre line in the patch.
#[derive(Debug, Clone)]
struct Line {
    /// Arms in one group (a through road, a way split) share an
    /// orientation and do not fade against each other.
    group: usize,
    /// +1: the along coordinate grows outward (away from the vertex).
    sigma: f64,
    /// The along coordinate at the line's start (the vertex).
    v0: f64,
    pts: Vec<P2>,
    cum: Vec<f64>,
    /// The mouth row (left, right).
    mouth: [P2; 2],
}

/// The nearest point of a line: (distance, signed across in the line's
/// orientation, along).
#[derive(Debug, Clone, Copy)]
struct Near {
    d: f64,
    u: f64,
    v: f64,
}

impl Line {
    fn near(&self, p: P2) -> Near {
        let mut best = Near {
            d: f64::INFINITY,
            u: 0.0,
            v: self.v0,
        };
        for k in 0..self.pts.len().saturating_sub(1) {
            let (a, b) = (self.pts[k], self.pts[k + 1]);
            let ab = sub(b, a);
            let l = norm(ab);
            if l < 1e-9 {
                continue;
            }
            let t = (dot(sub(p, a), ab) / (l * l)).clamp(0.0, 1.0);
            let q = add(a, mul(ab, t));
            let d = norm(sub(p, q));
            if d < best.d {
                let side = side_pos(mul(unit(ab), self.sigma));
                best = Near {
                    d,
                    u: dot(sub(p, q), side),
                    v: self.v0 + self.sigma * (self.cum[k] + t * l),
                };
            }
        }
        best
    }
}

/// The frame of a patch's wear: per arm its centre line.
#[derive(Debug, Clone)]
pub struct WearFrame {
    lines: Vec<Line>,
}

impl Patch {
    /// The arms that are one road through the patch: the through road, or
    /// the two arms of a patch with only two.
    pub fn one_road(&self) -> Option<[usize; 2]> {
        match (self.through, self.arms.len()) {
            (Some(t), _) => Some(t),
            (None, 2) => {
                let m = self.main_arm();
                Some([m, 1 - m])
            }
            _ => None,
        }
    }

    /// The frame the wear follows on this patch (see the module).
    pub fn wear_frame(&self) -> WearFrame {
        let pair = self.one_road();
        let mut lines: Vec<Line> = self
            .arms
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let mut pts = a.path.clone();
                if pts.len() < 2 {
                    pts = vec![sub(a.centre, a.t), a.centre];
                }
                let mut cum = vec![0.0];
                for w in pts.windows(2) {
                    cum.push(cum.last().copied().unwrap_or(0.0) + norm(sub(w[1], w[0])));
                }
                let sigma = if a.at_from { 1.0 } else { -1.0 };
                let len = cum.last().copied().unwrap_or(0.0);
                Line {
                    group: i,
                    sigma,
                    v0: a.along - sigma * len,
                    pts,
                    cum,
                    mouth: [[a.row[0][0], a.row[0][2]], [a.row[1][0], a.row[1][2]]],
                }
            })
            .collect();
        if let Some([a, b]) = pair {
            // The second arm continues the first: its orientation and its
            // along coordinate run on from the first's at the vertex.
            let (sa, v0) = (lines[a].sigma, lines[a].v0);
            lines[b].sigma = -sa;
            lines[b].v0 = v0;
            lines[b].group = lines[a].group;
        }
        WearFrame { lines }
    }
}

impl WearFrame {
    /// The arm whose centre line lies nearest to `p` (x, z).
    pub fn nearest(&self, p: P2) -> usize {
        (0..self.lines.len())
            .min_by(|&i, &j| self.lines[i].near(p).d.total_cmp(&self.lines[j].near(p).d))
            .unwrap_or(0)
    }

    /// (across, along) of `p` in the frame of arm `arm`'s centre line:
    /// across the signed distance from it (+ right of the orientation),
    /// along its arc length – the strip's at the arm's mouth.
    pub fn uv(&self, arm: usize, p: P2) -> [f64; 2] {
        let n = self.lines[arm].near(p);
        [n.u, n.v]
    }

    /// How much wear `p` keeps (0 none – 1 all) where it lies nearest to
    /// its own road: [`WearFrame::weight_in`] the nearest arm.
    pub fn weight(&self, p: P2) -> f64 {
        self.weight_in(self.nearest(p), p)
    }

    /// How much wear `p` keeps drawn in arm `arm`'s frame: by how much
    /// nearer it lies to that road's centre line than to the next road's
    /// (none where another road's line is nearer), in full within
    /// [`MOUTH_RAMP_M`] of the arm's mouth row.
    pub fn weight_in(&self, arm: usize, p: P2) -> f64 {
        let g = self.lines[arm].group;
        let (mut own, mut other) = (f64::INFINITY, f64::INFINITY);
        for l in &self.lines {
            let d = l.near(p).d;
            if l.group == g {
                own = own.min(d);
            } else {
                other = other.min(d);
            }
        }
        let [m0, m1] = self.lines[arm].mouth;
        let at_mouth = 1.0 - super::seg_dist(p, m0, m1) / MOUTH_RAMP_M;
        let x = ((other - own - FADE_FROM_M) / (FADE_TO_M - FADE_FROM_M)).clamp(0.0, 1.0);
        (x * x * (3.0 - 2.0 * x)).max(at_mouth)
    }
}

#[cfg(test)]
mod tests;
