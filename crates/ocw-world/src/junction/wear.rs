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
//! The places of the road surface plan (spec 4.8.10 W2c, `ocw-render`'s
//! `place_mesh`) had the same fault: one planar frame at the main member's
//! middle for the whole merged surface – the Klammrainweg fork in the
//! Black Forest north is such a place.
//!
//! The rule: on a junction surface whose road paints no lines (tracks,
//! unpaved roads, every surface without a through road) and on every place
//! each point takes the frame of the **nearest road's centre line**
//! ([`super::Arm::path`]: from the vertex along the edge to the mouth; a
//! place member's run) – across the signed distance from
//! that line, along its arc length, both meeting the arm's strip at its
//! mouth row exactly. A through road's two arms (or the two arms of a way
//! split) are one line, in the main arm's orientation. Where the lines of
//! two roads come together (round the vertex, in a fork's gore) there is
//! no one road to wear: the wear **fades out** ([`WearFrame::weight`]), by
//! how much nearer the point lies to its own road's line than to the next
//! road's – gone below [`FADE_FROM_M`], full beyond [`FADE_TO_M`] – and
//! comes back in full over the last [`MOUTH_RAMP_M`] before each mouth
//! row, where the strip goes on with its wear.
//!
//! **Past the end of a line** – the ground between the vertices of a
//! junction of several, across from a side road, outside a bend at the
//! vertex – the frame runs on straight ([`WearLine::near`]): the texture is
//! laid in the same coordinates, and with the along coordinate standing
//! still there it was smeared over up to half of a junction surface (spec
//! 4.6 *Texture in bends*).

use super::place::StoredPlace;
use super::{P2, Patch, add, dot, mul, norm, side_pos, sub, unit};
use crate::graph::RoadGraph;

/// The wear is gone where a point lies less than this much nearer to its
/// own road's centre line than to the next road's (m).
pub const FADE_FROM_M: f64 = 0.3;
/// … and full from this much (m).
pub const FADE_TO_M: f64 = 1.8;
/// The wear comes back in full over this many metres before an arm's
/// mouth row (m): it meets the strip there without a step, also where a
/// mouth lies close to the next road.
pub const MOUTH_RAMP_M: f64 = 1.5;

/// One road's centre line on a junction surface or a place.
#[derive(Debug, Clone)]
pub struct WearLine {
    /// The centre line (x, z).
    pub pts: Vec<P2>,
    /// The along coordinate at each point (the strip's).
    pub vs: Vec<f64>,
    /// +1: the strip runs in the order of `pts`, −1: against it (its
    /// right is then the left of `pts`).
    pub sigma: f64,
    /// Lines of one group (a through road, a way split) are one road: they
    /// do not fade against each other.
    pub group: usize,
    /// The mouth rows (left, right) where the line's strip goes on.
    pub mouths: Vec<[P2; 2]>,
}

/// Points of a line nearer to each other than this are one (m).
const SAME_POINT_M: f64 = 1e-6;

/// The nearest point of a line: (distance, signed across in the line's
/// orientation, along) and the way the along coordinate grows there.
#[derive(Debug, Clone, Copy)]
struct Near {
    d: f64,
    u: f64,
    v: f64,
    dir: P2,
}

impl WearLine {
    /// The line without points that lie on the one before them: its first
    /// and last segments have a direction to run on in ([`Self::near`]).
    fn without_twins(mut self) -> Self {
        let mut k = 1;
        while k < self.pts.len().min(self.vs.len()) {
            if self.pts.len() > 2 && norm(sub(self.pts[k], self.pts[k - 1])) < SAME_POINT_M {
                self.pts.remove(k);
                self.vs.remove(k);
            } else {
                k += 1;
            }
        }
        self
    }

    /// The nearest point of the line to `p`. Beyond the line's two ends the
    /// along coordinate runs on straight, a metre per metre, as the ride's
    /// (`road_feel`) does; the distance stays the one to the end.
    fn near(&self, p: P2) -> Near {
        let segments = self.pts.len().saturating_sub(1);
        let mut best = Near {
            d: f64::INFINITY,
            u: 0.0,
            v: self.vs.first().copied().unwrap_or(0.0),
            dir: [1.0, 0.0],
        };
        for k in 0..segments {
            let (a, b) = (self.pts[k], self.pts[k + 1]);
            let ab = sub(b, a);
            let l = norm(ab);
            if l < 1e-9 {
                continue;
            }
            let raw = dot(sub(p, a), ab) / (l * l);
            let t = raw.clamp(0.0, 1.0);
            let q = add(a, mul(ab, t));
            let d = norm(sub(p, q));
            if d < best.d {
                let dir = mul(unit(ab), self.sigma);
                let side = side_pos(dir);
                let past = if (k == 0 && raw < 0.0) || (k + 1 == segments && raw > 1.0) {
                    self.sigma * (raw - t) * l
                } else {
                    0.0
                };
                best = Near {
                    d,
                    u: dot(sub(p, q), side),
                    v: self.vs[k] + t * (self.vs[k + 1] - self.vs[k]) + past,
                    dir,
                };
            }
        }
        best
    }
}

/// The frame of a surface's wear: per road its centre line.
#[derive(Debug, Clone)]
pub struct WearFrame {
    lines: Vec<WearLine>,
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

    /// The frame the wear follows on this patch (see the module): a line
    /// per arm, from the vertex out to its mouth.
    pub fn wear_frame(&self) -> WearFrame {
        let mut lines: Vec<(WearLine, f64, f64)> = self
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
                let v0 = a.along - sigma * len;
                let line = WearLine {
                    vs: cum.iter().map(|c| v0 + sigma * c).collect(),
                    pts,
                    sigma,
                    group: i,
                    mouths: vec![[[a.row[0][0], a.row[0][2]], [a.row[1][0], a.row[1][2]]]],
                };
                (line, sigma, v0)
            })
            .collect();
        if let Some([a, b]) = self.one_road() {
            // The second arm continues the first: its orientation and its
            // along coordinate run on from the first's at the vertex – on a
            // junction of several vertices over the ground between the two
            // arms' own.
            let (sa, v0) = (lines[a].1, lines[a].2);
            let gap = norm(sub(lines[b].0.pts[0], lines[a].0.pts[0]));
            let g = lines[a].0.group;
            let l = &mut lines[b].0;
            let mut c = gap;
            l.vs = l
                .pts
                .iter()
                .enumerate()
                .map(|(k, q)| {
                    if k > 0 {
                        c += norm(sub(*q, l.pts[k - 1]));
                    }
                    v0 - sa * c
                })
                .collect();
            l.sigma = -sa;
            l.group = g;
        }
        WearFrame::new(lines.into_iter().map(|l| l.0).collect())
    }
}

impl StoredPlace {
    /// The frame the wear follows on this place (see the module): a line
    /// per member along its run, in its strip's orientation (`reversed`:
    /// per member, the strip runs against its edge); members that meet end
    /// to end within [`THROUGH_DEV_DEG`] of straight are one road.
    pub fn wear_frame(&self, g: &RoadGraph, reversed: &[bool]) -> WearFrame {
        let mut lines = Vec::new();
        let mut ends: Vec<[(P2, P2); 2]> = Vec::new();
        for (i, m) in self.members.iter().enumerate() {
            let Some(e) = g.edges.get(m.edge as usize) else {
                continue;
            };
            if e.points.len() < 2 {
                continue;
            }
            let cum = super::cumulative(&e.points);
            let (s0, s1) = (f64::from(m.s0.min(m.s1)), f64::from(m.s0.max(m.s1)));
            let (p0, f0) = super::frame_at(&e.points, &cum, s0);
            let (p1, f1) = super::frame_at(&e.points, &cum, s1);
            let mut pts = vec![p0];
            let mut ss = vec![s0];
            for (q, c) in e.points.iter().zip(&cum) {
                if *c > s0 + 1e-6 && *c < s1 - 1e-6 {
                    pts.push(*q);
                    ss.push(*c);
                }
            }
            pts.push(p1);
            ss.push(s1);
            let rev = reversed.get(i).copied().unwrap_or(false);
            let len = e.length_m();
            let mut vs: Vec<f64> = ss
                .iter()
                .map(|&s| {
                    if rev {
                        super::along_at(e, len) - super::along_at(e, s)
                    } else {
                        super::along_at(e, s)
                    }
                })
                .collect();
            // A run behind the end of its edge (cut at a streamed world's
            // 8 km line, the run counted on the whole one): the way it
            // goes on there.
            if pts.iter().all(|q| norm(sub(*q, p0)) < SAME_POINT_M) {
                let step = 0.01;
                pts = vec![p0, add(p0, mul(f0, step))];
                vs = vec![vs[0], vs[0] + if rev { -step } else { step }];
            }
            let half = e.width_m / 2.0;
            let mut mouths = Vec::new();
            for (k, (q, f)) in [(p0, f0), (p1, f1)].into_iter().enumerate() {
                if m.open[k] {
                    let r = mul(side_pos(f), half);
                    mouths.push([sub(q, r), add(q, r)]);
                }
            }
            ends.push([(p0, mul(f0, -1.0)), (p1, f1)]);
            lines.push(WearLine {
                pts,
                vs,
                sigma: if rev { -1.0 } else { 1.0 },
                group: lines.len(),
                mouths,
            });
        }
        // One road: two ends at one point, leaving within THROUGH_DEV_DEG
        // of opposite ways – the straightest pair there.
        let straight = (180.0 - super::THROUGH_DEV_DEG).to_radians().cos();
        let n = lines.len();
        for i in 0..n {
            for ei in 0..2 {
                let (pi, di) = ends[i][ei];
                let best = (0..n)
                    .filter(|&j| j != i)
                    .flat_map(|j| (0..2).map(move |ej| (j, ej)))
                    .filter(|&(j, ej)| norm(sub(ends[j][ej].0, pi)) < 0.5)
                    .map(|(j, ej)| (j, dot(di, ends[j][ej].1)))
                    .filter(|&(_, c)| c <= straight)
                    .min_by(|a, b| a.1.total_cmp(&b.1));
                if let Some((j, _)) = best {
                    let (gi, gj) = (lines[i].group, lines[j].group);
                    if gi != gj {
                        for l in &mut lines {
                            if l.group == gj {
                                l.group = gi;
                            }
                        }
                    }
                }
            }
        }
        WearFrame::new(lines)
    }
}

impl WearFrame {
    /// A frame of these lines.
    pub fn new(lines: Vec<WearLine>) -> Self {
        Self {
            lines: lines.into_iter().map(WearLine::without_twins).collect(),
        }
    }

    /// Whether the frame has no line.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The arm whose centre line lies nearest to `p` (x, z).
    pub fn nearest(&self, p: P2) -> usize {
        (0..self.lines.len())
            .min_by(|&i, &j| self.lines[i].near(p).d.total_cmp(&self.lines[j].near(p).d))
            .unwrap_or(0)
    }

    /// [`Self::nearest`] among the arms `of` names (`None`: none of them).
    pub fn nearest_of(&self, p: P2, of: impl Fn(usize) -> bool) -> Option<usize> {
        (0..self.lines.len())
            .filter(|&i| of(i))
            .min_by(|&i, &j| self.lines[i].near(p).d.total_cmp(&self.lines[j].near(p).d))
    }

    /// How far `p` lies from arm `arm`'s centre line (m).
    pub fn off(&self, arm: usize, p: P2) -> f64 {
        self.lines[arm].near(p).d
    }

    /// (across, along) of `p` in the frame of arm `arm`'s centre line:
    /// across the signed distance from it (+ right of the orientation),
    /// along its arc length – the strip's at the arm's mouth.
    pub fn uv(&self, arm: usize, p: P2) -> [f64; 2] {
        let n = self.lines[arm].near(p);
        [n.u, n.v]
    }

    /// The way (x, z; unit) the along coordinate of arm `arm`'s line grows
    /// where it lies nearest to `p`.
    pub fn along_dir(&self, arm: usize, p: P2) -> P2 {
        self.lines[arm].near(p).dir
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
        let at_mouth = self.lines[arm]
            .mouths
            .iter()
            .map(|[m0, m1]| 1.0 - super::seg_dist(p, *m0, *m1) / MOUTH_RAMP_M)
            .fold(0.0, f64::max);
        let x = ((other - own - FADE_FROM_M) / (FADE_TO_M - FADE_FROM_M)).clamp(0.0, 1.0);
        (x * x * (3.0 - 2.0 * x)).max(at_mouth)
    }
}

#[cfg(test)]
mod tests;
