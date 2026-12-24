//! The mouths of tunnels (spec 3.2 *Tunnels*, *The portals close*,
//! 2026-12-24): where a roofed stretch ends, which plane its portal stands
//! in and the road in front of it – also where the tunnel's way ends right
//! at the portal and another way goes on. Shared by the drawing (lining,
//! frame, wing walls, the terrain's cut), the rule that nothing stands in a
//! tunnel ([`super::space`]) and the checks.

use std::collections::BTreeMap;

use super::{AxisSample, COLLAR_M, ROOF_PROBES, Section, SectionKind, TunnelSections, point_dir};
use crate::graph::{Edge, RoadGraph};

/// The ground is kept off the road in front of a portal at most this far
/// (m): the terrain is a 5 – 10 m grid, so the slope over the tunnel comes
/// down over the road up to a cell's diagonal in front of it.
pub const APPROACH_M: f64 = 14.0;
/// Sampling step along the road in front of a portal (m).
pub const MOUTH_STEP_M: f64 = 1.0;
/// Ground at most this high over the road's surface is not in the way (m).
pub const CLEAR_TOL_M: f64 = 0.02;
/// Under this much ground (m) a tube that ends with nothing behind it goes
/// on in the hill.
const DEEP_M: f64 = 1.0;
/// A way goes on as another where it turns by less than this (its cosine:
/// 60 degrees).
const GOES_ON_COS: f64 = 0.5;

/// Whether a stretch of this kind has a roof all round (a tube or a box).
pub fn roofed(k: SectionKind) -> bool {
    matches!(k, SectionKind::Bored | SectionKind::Box)
}

/// The edge a way goes on as at one of its ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Next {
    /// Index of the edge in the graph.
    pub edge: u32,
    /// It goes on from that edge's start (else from its end, backwards).
    pub at_start: bool,
}

/// The unit direction in which `e` leaves its end `end` (0: its start,
/// 1: its end), out of the edge.
fn outward(e: &Edge, end: usize) -> [f64; 2] {
    let len = e.length_m();
    // Over the first metres: a vertex's last centimetres say little.
    let (a, b) = if end == 0 {
        (0.0, 3.0)
    } else {
        (len, len - 3.0)
    };
    let (p, _) = point_dir(&e.points, a);
    let (q, _) = point_dir(&e.points, b.clamp(0.0, len));
    let (dx, dz) = (p[0] - q[0], p[1] - q[1]);
    let l = dx.hypot(dz).max(1e-9);
    [dx / l, dz / l]
}

/// What each end of the edges `wanted` goes on as: the way with the least
/// turn, a tunnel before any other. One pass over the graph.
pub fn goes_on(g: &RoadGraph, wanted: &[u32]) -> BTreeMap<u32, [Option<Next>; 2]> {
    let mut at: BTreeMap<u32, Vec<Next>> = BTreeMap::new();
    for &i in wanted {
        let e = &g.edges[i as usize];
        at.entry(e.from.0).or_default();
        at.entry(e.to.0).or_default();
    }
    for (i, e) in g.edges.iter().enumerate() {
        if e.points.len() < 2 {
            continue;
        }
        for (v, at_start) in [(e.from.0, true), (e.to.0, false)] {
            if let Some(l) = at.get_mut(&v) {
                l.push(Next {
                    edge: i as u32,
                    at_start,
                });
            }
        }
    }
    wanted
        .iter()
        .map(|&i| {
            let e = &g.edges[i as usize];
            let pick = |end: usize| {
                let v = if end == 0 { e.from.0 } else { e.to.0 };
                let d = outward(e, end);
                at.get(&v)?
                    .iter()
                    .filter(|n| n.edge != i)
                    .filter_map(|n| {
                        let o = &g.edges[n.edge as usize];
                        let b = outward(o, usize::from(!n.at_start));
                        let cos = -(d[0] * b[0] + d[1] * b[1]);
                        (cos >= GOES_ON_COS).then_some((o.tunnel, cos, *n))
                    })
                    .max_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)))
                    .map(|x| x.2)
            };
            (i, [pick(0), pick(1)])
        })
        .collect()
}

/// A point of the road in front of a portal, seen outwards.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoadPoint {
    pub p: [f64; 2],
    /// Unit direction out of the tunnel.
    pub dir: [f64; 2],
    pub y: f64,
    pub width: f64,
}

/// The road from `s` on edge `e` outwards (`out` −1 towards its start, +1
/// towards its end) every [`MOUTH_STEP_M`] for `len` metres, on along the
/// next edge where this one ends; it stops before a bridge and where the
/// next way is a tunnel again.
pub fn road_out(
    g: &RoadGraph,
    e: &Edge,
    next: Option<Next>,
    s: f64,
    out: f64,
    len: f64,
) -> Vec<RoadPoint> {
    let total = e.length_m();
    let own = if out < 0.0 { s } else { total - s };
    let next = next
        .map(|n| (&g.edges[n.edge as usize], n.at_start))
        .filter(|(o, _)| !o.bridge && !o.tunnel && !o.profile.is_empty());
    let n = (len / MOUTH_STEP_M).round() as usize;
    let mut pts = Vec::with_capacity(n + 1);
    for k in 0..=n {
        let d = k as f64 * MOUTH_STEP_M;
        let (e, at, sign) = if d <= own + 1e-9 {
            (e, s + out * d, out)
        } else {
            let Some((o, at_start)) = next else { break };
            let (l, d) = (o.length_m(), d - own);
            if d > l {
                break;
            }
            if at_start {
                (o, d, 1.0)
            } else {
                (o, l - d, -1.0)
            }
        };
        let (p, dir) = point_dir(&e.points, at);
        let Some(y) = e.height_at(at) else { break };
        pts.push(RoadPoint {
            p,
            dir: [dir[0] * sign, dir[1] * sign],
            y,
            width: e.width_m,
        });
    }
    pts
}

/// The mouth of a roofed stretch: its portal and the road in front of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Mouth {
    /// The portal's plane: distance from the edge's start (m).
    pub s: f64,
    /// Out of the tunnel along the edge: −1 towards its start, +1 its end.
    pub out: f64,
    /// The roofed stretch's kind (a gallery where its open end is meant).
    pub kind: SectionKind,
    /// What lies in front of it.
    pub beyond: SectionKind,
    /// The road in front, from the plane outwards every [`MOUTH_STEP_M`]
    /// (`s`: from the plane; `dir` outwards, so left and right are those of
    /// somebody riding out).
    pub road: Vec<AxisSample>,
}

/// A sample of the road at `q` against the ground: the tube there `half`
/// wide each side.
fn sample(
    q: &RoadPoint,
    s: f64,
    half: f64,
    ground: &dyn Fn(f64, f64) -> Option<f64>,
) -> Option<AxisSample> {
    super::sample_at(s, q.p, q.dir, q.y, half, ground)
}

impl Mouth {
    /// How far in front of the portal the ground lies over the road's
    /// surface somewhere between the walls (m; 0: nowhere).
    pub fn blocked_m(&self) -> f64 {
        self.road
            .iter()
            .filter(|x| (0..ROOF_PROBES.len()).any(|k| x.over(k) > CLEAR_TOL_M))
            .map(|x| x.s)
            .fold(0.0, f64::max)
    }

    /// The length the ground is cut and held back by walls (m): as far as
    /// it lies over the road, and a step more; 0 where it does not.
    pub fn approach_m(&self) -> f64 {
        let b = self.blocked_m();
        let last = self.road.last().map_or(0.0, |x| x.s);
        if b > 0.0
            || self
                .road
                .first()
                .is_some_and(|x| (0..5).any(|k| x.over(k) > CLEAR_TOL_M))
        {
            (b + MOUTH_STEP_M).min(last)
        } else {
            0.0
        }
    }
}

/// Whether the tunnel goes on roofed in `n` (its stored sections, else
/// true).
fn goes_on_roofed(g: &RoadGraph, n: Next, stored: Option<&TunnelSections>) -> bool {
    let o = &g.edges[n.edge as usize];
    if !o.tunnel {
        return false;
    }
    let Some(secs) = stored.and_then(|t| t.edges.get(&o.id.0)) else {
        return true;
    };
    let end = if n.at_start {
        secs.first()
    } else {
        secs.last()
    };
    end.is_none_or(|s| s.kind != SectionKind::Open)
}

/// Whether the hill covers the tube at `s` of `e`: where the way ends there
/// (cut off by the region's or the loaded tiles' border) is no mouth.
fn deep(e: &Edge, s: f64, half: f64, ground: &dyn Fn(f64, f64) -> Option<f64>) -> bool {
    let (p, dir) = point_dir(&e.points, s);
    e.height_at(s)
        .and_then(|y| super::sample_at(s, p, dir, y, half, ground))
        .is_some_and(|x| x.roof_cover() >= DEEP_M)
}

/// The mouths of tunnel edge `e` with its `sections`: every end of a
/// roofed stretch or a gallery that does not go on under a roof. `next`:
/// what the edge goes on as ([`goes_on`]); `stored` the other tunnels'
/// sections.
pub fn mouths(
    g: &RoadGraph,
    e: &Edge,
    sections: &[Section],
    next: [Option<Next>; 2],
    stored: Option<&TunnelSections>,
    ground: &dyn Fn(f64, f64) -> Option<f64>,
) -> Vec<Mouth> {
    let total = e.length_m();
    let half = super::half_width(e.width_m);
    let mut out = Vec::new();
    for (i, k) in sections.iter().enumerate() {
        if k.kind == SectionKind::Open {
            continue;
        }
        for (sign, edge_s) in [(-1.0, k.from), (1.0, k.to)] {
            let beside = if sign < 0.0 {
                i.checked_sub(1).and_then(|j| sections.get(j))
            } else {
                sections.get(i + 1)
            };
            let end = usize::from(sign > 0.0);
            let beyond = match beside {
                Some(b) => b.kind,
                None if next[end].is_some_and(|n| goes_on_roofed(g, n, stored)) => continue,
                None if next[end].is_none() && roofed(k.kind) && deep(e, edge_s, half, ground) => {
                    continue;
                }
                None => SectionKind::Open,
            };
            // A tube's portal also stands before a gallery; under one roof
            // with another tube or a box there is none, and a gallery's end
            // at a tube is the tube's mouth.
            let has = if roofed(k.kind) {
                !roofed(beyond)
            } else {
                beyond == SectionKind::Open
            };
            if !has {
                continue;
            }
            let s = if roofed(k.kind) {
                (edge_s + sign * COLLAR_M).clamp(0.0, total)
            } else {
                edge_s
            };
            // As far as the road lies open: not into the next roof.
            let mut len = APPROACH_M;
            if let Some(b) = beside {
                let far = if sign < 0.0 { s - b.from } else { b.to - s };
                let more = if sign < 0.0 {
                    i.checked_sub(2).is_some()
                } else {
                    i + 2 < sections.len()
                };
                if more {
                    len = len.min((far - COLLAR_M).max(0.0));
                }
            }
            let road = if beyond == SectionKind::Open {
                road_out(g, e, next[end], s, sign, len)
            } else {
                // Before a gallery: only the plane.
                road_out(g, e, None, s, sign, 0.0)
            };
            let road = road
                .iter()
                .enumerate()
                .map_while(|(n, q)| {
                    let h = half.max(super::half_width(q.width));
                    sample(q, n as f64 * MOUTH_STEP_M, h, ground)
                })
                .collect();
            out.push(Mouth {
                s,
                out: sign,
                kind: k.kind,
                beyond,
                road,
            });
        }
    }
    out
}
