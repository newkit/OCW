//! The mouths of tunnels (spec 3.2 *Tunnels*, *The portals close*,
//! 2026-12-24): where a roofed stretch ends, which plane its portal stands
//! in and the road in front of it – also where the tunnel's way ends right
//! at the portal and another way goes on. Shared by the drawing (lining,
//! frame, wing walls, the terrain's cut), the rule that nothing stands in a
//! tunnel ([`super::space`]) and the checks.

use std::collections::{BTreeMap, HashMap};

use super::{AxisSample, COLLAR_M, ROOF_PROBES, Section, SectionKind, TunnelSections, point_dir};
use crate::graph::{Edge, RoadGraph};

/// The ground is kept off the road in front of a portal at most this far
/// (m): the terrain is a 5 – 10 m grid, so the slope over the tunnel comes
/// down over the road up to a cell's diagonal in front of it, and a road
/// leaving along the slope has it beside it for longer. Only as far as it
/// does ([`Mouth::blocked_m`]).
pub const APPROACH_M: f64 = 60.0;
/// So many clear metres end the ground in front of a portal: what comes
/// after them is not the hill over the tunnel.
const CLEAR_RUN_M: f64 = 3.0;
/// The road's direction in front of a portal is the mean over this far each
/// way (m): at a sharp bend the walls beside it would fold over each other.
const BEND_M: usize = 4;
/// The walls turn at most by this over their distance from the road's middle
/// (rad per metre times metre; at 1 the inner one would turn on the spot).
const TURN: f64 = 0.7;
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
/// A road in the open goes on also where it turns off right at the portal,
/// up to this (its cosine: a little over a right angle).
const TURNS_OFF_COS: f64 = -0.2;
/// Where no road goes on at all, the ground is kept off a portal this far
/// (m).
const END_M: f64 = 3.0;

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
    /// The edges after it, as `edge` and `at_start`, where the ones before
    /// are shorter than the road in front of a portal ([`APPROACH_M`]).
    pub then: [Option<(u32, bool)>; 3],
}

impl Next {
    /// The edge and those after it.
    pub fn chain(self) -> impl Iterator<Item = (u32, bool)> {
        std::iter::once((self.edge, self.at_start)).chain(self.then.into_iter().flatten())
    }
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

/// What each of the `ends` (an edge and its end, 0 or 1) goes on as: the way
/// with the least turn, a tunnel before any other. One pass over the graph.
fn goes_on_as(g: &RoadGraph, ends: &[(u32, usize)]) -> Vec<Option<(u32, bool)>> {
    let vertex = |&(i, end): &(u32, usize)| {
        let e = &g.edges[i as usize];
        if end == 0 { e.from.0 } else { e.to.0 }
    };
    let mut at: HashMap<u32, Vec<(u32, bool)>> =
        ends.iter().map(|x| (vertex(x), Vec::new())).collect();
    if at.is_empty() {
        return Vec::new();
    }
    for (i, e) in g.edges.iter().enumerate() {
        if e.points.len() < 2 {
            continue;
        }
        for (v, at_start) in [(e.from.0, true), (e.to.0, false)] {
            if let Some(l) = at.get_mut(&v) {
                l.push((i as u32, at_start));
            }
        }
    }
    ends.iter()
        .map(|x| {
            let d = outward(&g.edges[x.0 as usize], x.1);
            at.get(&vertex(x))?
                .iter()
                .filter(|n| n.0 != x.0)
                .filter_map(|n| {
                    let o = &g.edges[n.0 as usize];
                    let b = outward(o, usize::from(!n.1));
                    let cos = -(d[0] * b[0] + d[1] * b[1]);
                    let tunnel = o.tunnel && cos >= GOES_ON_COS;
                    (tunnel || !o.tunnel && cos >= TURNS_OFF_COS).then_some((tunnel, cos, *n))
                })
                .max_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)))
                .map(|x| x.2)
        })
        .collect()
}

/// What each end of the edges `wanted` goes on as: the way with the least
/// turn, a tunnel before any other, and the ways after it as far as the road
/// in front of a portal reaches.
pub fn goes_on(g: &RoadGraph, wanted: &[u32]) -> BTreeMap<u32, [Option<Next>; 2]> {
    let ends: Vec<(u32, usize)> = wanted.iter().flat_map(|&i| [(i, 0), (i, 1)]).collect();
    let mut next: Vec<Option<Next>> = goes_on_as(g, &ends)
        .into_iter()
        .map(|n| {
            n.map(|(edge, at_start)| Next {
                edge,
                at_start,
                then: [None; 3],
            })
        })
        .collect();
    for k in 0..3 {
        // Those whose ways so far are too short: at their far ends.
        let short: Vec<(usize, (u32, usize))> = next
            .iter()
            .enumerate()
            .filter_map(|(i, n)| {
                let n = (*n)?;
                let len: f64 = n.chain().map(|(e, _)| g.edges[e as usize].length_m()).sum();
                let (e, at_start) = n.chain().last()?;
                (len < APPROACH_M && n.chain().count() == k + 1)
                    .then_some((i, (e, usize::from(at_start))))
            })
            .collect();
        let ends: Vec<(u32, usize)> = short.iter().map(|x| x.1).collect();
        for ((i, _), n) in short.iter().zip(goes_on_as(g, &ends)) {
            if let Some(x) = &mut next[*i] {
                x.then[k] = n;
            }
        }
    }
    wanted
        .iter()
        .zip(next.as_chunks::<2>().0)
        .map(|(&i, n)| (i, *n))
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
/// edges `next` (each with where it begins and how far it is open) where
/// this one ends.
pub fn road_out(
    g: &RoadGraph,
    e: &Edge,
    next: &[(u32, bool, f64)],
    s: f64,
    out: f64,
    len: f64,
) -> Vec<RoadPoint> {
    // (edge, from where, which way, how far)
    let total = e.length_m();
    let mut parts = vec![(e, s, out, if out < 0.0 { s } else { total - s })];
    for &(i, at_start, open) in next {
        let o = &g.edges[i as usize];
        if o.profile.is_empty() || open <= 0.0 {
            break;
        }
        let l = o.length_m();
        parts.push(if at_start {
            (o, 0.0, 1.0, l.min(open))
        } else {
            (o, l, -1.0, l.min(open))
        });
        if open < l {
            break;
        }
    }
    let n = (len / MOUTH_STEP_M).round() as usize;
    let mut pts = Vec::with_capacity(n + 1);
    for k in 0..=n {
        let mut d = k as f64 * MOUTH_STEP_M;
        let Some(&(e, from, sign, _)) = parts.iter().find(|x| {
            let here = d <= x.3 + 1e-9;
            if !here {
                d -= x.3;
            }
            here
        }) else {
            break;
        };
        let at = from + sign * d;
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

/// The road in front of a portal counts as bent where it runs at more than
/// this to the walls' direction (a cosine; 3.6 degrees).
const STRAIGHT_COS: f64 = 0.998;
/// The floor under a bend lies this much under the road (m).
const BEND_DROP_M: f64 = 0.12;
/// And this much under another way beside it (m), from so far beside that on.
const OTHER_DROP_M: f64 = 0.03;
const BESIDE_M: f64 = 1.0;
/// Another way this much lower is a road of its own level (m).
const LEVEL_M: f64 = 0.6;
/// No wall stands closer to another way's edge than this (m).
const CLEAR_M: f64 = 0.3;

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
    /// So many of them lie on a road; those after it are straight on where
    /// no road goes on.
    pub on_road: usize,
    /// Other ways beside or over the road in front of the portal (a fork's
    /// arms, a twin tunnel's road, a road on the hill): points along them
    /// every [`MOUTH_STEP_M`] with their height and half their width
    /// ([`find_others`]; empty until then).
    pub others: Vec<Vec<([f64; 2], f64, f64)>>,
}

/// The height of the line `pts` where it is nearest to `q`, and how far it
/// is from there.
fn nearest_y(pts: impl Iterator<Item = ([f64; 2], f64)>, q: [f64; 2]) -> Option<(f64, f64)> {
    let mut last = None::<([f64; 2], f64)>;
    let mut best = None::<(f64, f64)>;
    for (p, y) in pts {
        let (a, ya) = last.replace((p, y)).unwrap_or((p, y));
        let d = [p[0] - a[0], p[1] - a[1]];
        let t =
            ((q[0] - a[0]) * d[0] + (q[1] - a[1]) * d[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-9);
        let t = t.clamp(0.0, 1.0);
        let off = (a[0] + d[0] * t - q[0]).hypot(a[1] + d[1] * t - q[1]);
        if best.is_none_or(|b| off < b.1) {
            best = Some((ya + (y - ya) * t, off));
        }
    }
    best
}

/// Whether the ground lies over the road's surface somewhere between the
/// walls at `x`.
fn blocks(x: &AxisSample) -> bool {
    (0..ROOF_PROBES.len()).any(|k| x.over(k) > CLEAR_TOL_M)
}

/// `road` with its directions eased over [`BEND_M`], the portal's own kept
/// and turning on from it no faster than walls `half` beside it can.
fn eased(road: &[RoadPoint], half: f64) -> Vec<RoadPoint> {
    let mut out: Vec<RoadPoint> = (0..road.len())
        .map(|i| {
            let r = BEND_M.min(i).min(road.len() - 1 - i);
            let (mut x, mut z) = (0.0, 0.0);
            for q in &road[i - r..=i + r] {
                x += q.dir[0];
                z += q.dir[1];
            }
            let l = x.hypot(z);
            let dir = if l > 1e-6 {
                [x / l, z / l]
            } else {
                road[i].dir
            };
            RoadPoint { dir, ..road[i] }
        })
        .collect();
    let most = TURN * MOUTH_STEP_M / half.max(1.0);
    for i in 1..out.len() {
        let (a, b) = (out[i - 1].dir, out[i].dir);
        let turn = (a[0] * b[1] - a[1] * b[0]).atan2(a[0] * b[0] + a[1] * b[1]);
        if turn.abs() > most {
            let (sin, cos) = (most * turn.signum()).sin_cos();
            out[i].dir = [a[0] * cos - a[1] * sin, a[0] * sin + a[1] * cos];
        }
    }
    out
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
        let mut last = 0.0;
        for x in &self.road {
            if x.s - last > CLEAR_RUN_M {
                break;
            }
            if blocks(x) {
                last = x.s;
            }
        }
        last
    }

    /// How much lower than the road the floor beside and under it lies `s`
    /// metres in front of the portal, and the terrain's cut with it (m):
    /// where the road bends, floor and road surface do not run along the
    /// same lines (the floor would come up through the road), and on a slope
    /// the road's surface lies lower beside its middle than the walls'
    /// lines say; and as low as another way beside it (a fork's arm, a twin
    /// tunnel's road) where the floor reaches over that.
    /// This is the lowest place across; [`Self::floor_drop_at`] a single one.
    pub fn floor_drop(&self, s: f64) -> f64 {
        let on = &self.road[..self.on_road.min(self.road.len())];
        let bent = self.bent(s);
        let drop = if bent { BEND_DROP_M } else { 0.0 };
        if !bent && self.others.is_empty() {
            return drop;
        }
        let i = on.partition_point(|x| x.s < s);
        let Some((a, b)) = on.get(i.saturating_sub(1)).zip(on.get(i).or(on.last())) else {
            return drop;
        };
        let t = ((s - a.s) / (b.s - a.s).max(1e-9)).clamp(0.0, 1.0);
        let y = a.road_y + (b.road_y - a.road_y) * t;
        (-4..=4)
            .map(|k| {
                let l = f64::from(k) / 4.0 * a.half;
                let (p, q) = (a.at(l), b.at(l));
                let q = [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t];
                self.floor_drop_at(s, q, y)
            })
            .fold(drop, f64::max)
    }

    /// Whether the road bends within a step of `s`.
    fn bent(&self, s: f64) -> bool {
        self.road[..self.on_road.min(self.road.len())]
            .windows(2)
            .filter(|w| w[0].s < s + MOUTH_STEP_M && w[1].s > s - MOUTH_STEP_M)
            .any(|w| {
                let d = [w[1].p[0] - w[0].p[0], w[1].p[1] - w[0].p[1]];
                let l = d[0].hypot(d[1]).max(1e-9);
                w.iter()
                    .any(|x| (d[0] * x.dir[0] + d[1] * x.dir[1]) / l < STRAIGHT_COS)
            })
    }

    /// How much lower than the road's middle (its height `y`, `s` metres in
    /// front of the portal) the floor lies at `q` between the walls there.
    pub fn floor_drop_at(&self, s: f64, q: [f64; 2], y: f64) -> f64 {
        let mut drop = 0.0f64;
        if self.bent(s) {
            let near = self.road[..self.on_road.min(self.road.len())]
                .iter()
                .filter(|x| (x.s - s).abs() <= x.half + MOUTH_STEP_M)
                .map(|x| (x.p, x.road_y));
            let there = nearest_y(near, q).map_or(y, |n| n.0.min(y));
            drop = y - there + BEND_DROP_M;
        }
        for o in &self.others {
            if let Some((there, off)) = nearest_y(o.iter().map(|x| (x.0, x.1)), q)
                && off <= o[0].2 + BESIDE_M
                && (0.0..LEVEL_M).contains(&(y - there))
            {
                drop = drop.max(y - there + OTHER_DROP_M);
            }
        }
        drop
    }

    /// How high something may stand at `q` over the road's height `y` (m):
    /// just under the surface of another way there or right beside it (one
    /// well below is under the ground); infinite where there is none.
    pub fn top_limit(&self, q: [f64; 2], y: f64) -> f64 {
        self.others
            .iter()
            .filter_map(|o| {
                let (there, off) = nearest_y(o.iter().map(|x| (x.0, x.1)), q)?;
                (off <= o[0].2 + CLEAR_M && there > y - 1.5).then_some(there - y - 0.05)
            })
            .fold(f64::INFINITY, f64::min)
    }

    /// The length the ground is cut and held back by walls (m): as far as
    /// it lies over the road, and a step more; 0 where it does not.
    pub fn approach_m(&self) -> f64 {
        if matches!(self.beyond, SectionKind::Gallery { .. }) {
            return 0.0; // the gallery's own walls and cut go on there
        }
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

/// How far the way lies open in `n` (m): a tunnel's as far as its first
/// open stretch, short of the next tube's collar.
fn open_in(g: &RoadGraph, (edge, at_start): (u32, bool), stored: Option<&TunnelSections>) -> f64 {
    let o = &g.edges[edge as usize];
    if !o.tunnel {
        return f64::INFINITY;
    }
    let Some(secs) = stored.and_then(|t| t.edges.get(&o.id.0)) else {
        return 0.0;
    };
    let end = if at_start { secs.first() } else { secs.last() };
    match end {
        Some(s) if s.kind == SectionKind::Open && secs.len() > 1 => s.to - s.from - COLLAR_M,
        Some(s) if s.kind == SectionKind::Open => f64::INFINITY,
        _ => 0.0,
    }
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
    let e = &*super::unhooked(e);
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
            // It ends at the next roof, not because no road goes on.
            let mut roof_ahead = len < APPROACH_M;
            let road = if beyond == SectionKind::Open {
                let on: Vec<(u32, bool, f64)> = next[end]
                    .into_iter()
                    .flat_map(Next::chain)
                    .map(|n| (n.0, n.1, open_in(g, n, stored)))
                    .collect();
                roof_ahead |= on.iter().any(|n| n.2 < g.edges[n.0 as usize].length_m());
                road_out(g, e, &on, s, sign, len)
            } else {
                // Before a gallery: only the frame's floor.
                road_out(g, e, &[], s, sign, MOUTH_STEP_M)
            };
            let road = eased(&road, half);
            let n = road.len();
            let mut last = road.last().copied();
            let mut clear = 0.0;
            let mut road: Vec<AxisSample> = road
                .iter()
                .enumerate()
                .map_while(|(n, q)| {
                    if clear > CLEAR_RUN_M {
                        return None; // the hill ended: no need to look on
                    }
                    let h = half.max(super::half_width(q.width));
                    let x = sample(q, n as f64 * MOUTH_STEP_M, h, ground)?;
                    clear = if blocks(&x) {
                        0.0
                    } else {
                        clear + MOUTH_STEP_M
                    };
                    Some(x)
                })
                .collect();
            // Where no way goes on (a crossing right at the portal): straight
            // on while the hill still lies over the road, a step at least for
            // the frame.
            let on_road = road.len();
            let end = if beyond == SectionKind::Open && !roof_ahead {
                (n as f64 - 1.0) * MOUTH_STEP_M + END_M
            } else {
                MOUTH_STEP_M
            };
            while road.len() >= n && (road.len() as f64) * MOUTH_STEP_M <= end {
                let over = road
                    .last()
                    .is_some_and(|x| (1..4).any(|k| x.over(k) > CLEAR_TOL_M));
                let Some(q) = last.as_mut().filter(|_| over || road.len() < 2) else {
                    break;
                };
                q.p = [
                    q.p[0] + q.dir[0] * MOUTH_STEP_M,
                    q.p[1] + q.dir[1] * MOUTH_STEP_M,
                ];
                let h = half.max(super::half_width(q.width));
                let Some(x) = sample(q, road.len() as f64 * MOUTH_STEP_M, h, ground) else {
                    break;
                };
                road.push(x);
            }
            out.push(Mouth {
                s,
                out: sign,
                kind: k.kind,
                beyond,
                road,
                on_road,
                others: Vec::new(),
            });
        }
    }
    out
}

/// Fills in [`Mouth::others`] of tunnel edge `tunnel`'s `mouths`; `next` as
/// they were found with. One pass over the graph.
pub fn find_others(g: &RoadGraph, tunnel: u32, next: [Option<Next>; 2], mouths: &mut [Mouth]) {
    // As far as anything of the portal reaches beside its road.
    const REACH_M: f64 = 2.0;
    let boxes: Vec<_> = mouths
        .iter()
        .map(|m| {
            let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
            for x in &m.road {
                for j in 0..2 {
                    lo[j] = lo[j].min(x.p[j] - x.half - REACH_M);
                    hi[j] = hi[j].max(x.p[j] + x.half + REACH_M);
                }
            }
            (lo, hi)
        })
        .collect();
    for (i, o) in g.edges.iter().enumerate() {
        let i = i as u32;
        if i == tunnel || o.profile.is_empty() {
            continue;
        }
        let r = o.width_m / 2.0;
        let mut pts = None;
        for (m, (lo, hi)) in mouths.iter_mut().zip(&boxes) {
            let end = usize::from(m.out > 0.0);
            let own = next[end].is_some_and(|n| n.chain().any(|c| c.0 == i));
            let near = |w: &[[f64; 2]]| {
                (0..2).all(|j| w[0][j].min(w[1][j]) - r < hi[j] && w[0][j].max(w[1][j]) + r > lo[j])
            };
            if own || !o.points.windows(2).any(near) {
                continue;
            }
            let pts = pts.get_or_insert_with(|| road_out(g, o, &[], 0.0, 1.0, o.length_m()));
            let near = |q: &RoadPoint| {
                m.road
                    .iter()
                    .any(|x| (x.p[0] - q.p[0]).hypot(x.p[1] - q.p[1]) < x.half + r + REACH_M)
            };
            let (Some(from), Some(to)) = (pts.iter().position(near), pts.iter().rposition(near))
            else {
                continue;
            };
            let part = &pts[from.saturating_sub(1)..(to + 2).min(pts.len())];
            m.others.push(part.iter().map(|x| (x.p, x.y, r)).collect());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixture::{LEVEL, Shape, TO, TUNNEL, world};
    use super::*;
    use crate::graph::{RoadClass, VertexId};

    /// The mouths of the made-up tunnel in graph `g`, sorted by `s`.
    fn of(g: &RoadGraph, pkg: &crate::package::WorldPackage) -> Vec<Mouth> {
        let i = TUNNEL as u32;
        let stored = pkg.look.tunnels.as_ref();
        let e = &g.edges[TUNNEL];
        let ground = |x: f64, z: f64| pkg.surface_height(x, z);
        let next = goes_on(g, &[i])[&i];
        let sections = &stored.unwrap().edges[&e.id.0];
        let mut m = mouths(g, e, sections, next, stored, &ground);
        find_others(g, i, next, &mut m);
        m
    }

    /// Two tunnels side by side (Andorra, 2026-12-25): the floor of the higher one lay 9 cm over the
    /// other's lane.
    #[test]
    fn floor_and_walls_keep_off_another_way_beside_the_portal() {
        let pkg = world(&Shape::default());
        let mut g = (**pkg.graph.as_ref().unwrap()).clone();
        let before = of(&g, &pkg);
        let out = before.iter().find(|m| m.out > 0.0).unwrap();
        assert!(out.others.is_empty());
        assert_eq!(out.floor_drop(2.0), 0.0);
        // The other arm, 13 cm lower, 6.6 m beside it, back into the hill.
        let mut e = g.edges[TUNNEL].clone();
        e.id.0 = 99;
        e.class = RoadClass::Secondary;
        let end = e.to;
        e.from = end;
        e.to = VertexId(0);
        e.points = vec![[TO + 20.0, 500.0], [TO + 18.0, 506.6], [TO - 60.0, 506.6]];
        for (k, y) in e.profile.iter_mut().enumerate() {
            *y = if k == 0 { LEVEL } else { LEVEL - 0.13 };
        }
        g.edges.push(e);
        let after = of(&g, &pkg);
        let out = after.iter().find(|m| m.out > 0.0).unwrap();
        assert_eq!(out.others.len(), 1);
        // No wall higher than its lane, any height on the other side.
        assert!(out.top_limit([TO + 4.0, 505.0], LEVEL) < 0.0);
        assert!(out.top_limit([TO + 4.0, 495.0], LEVEL).is_infinite());
        let d = out.floor_drop(2.0);
        assert!((d - 0.16).abs() < 0.02, "{d}");
        // The other portal has nothing beside it.
        let back = after.iter().find(|m| m.out < 0.0).unwrap();
        assert!(back.others.is_empty());
    }

    /// A tunnel whose last metre turns back into it (way 384526594,
    /// 2026-12-30): its portal looks out of the hill, not into the tube, and
    /// nothing else of it moves.
    #[test]
    fn a_tunnel_that_turns_back_at_its_end_opens_out_of_the_hill() {
        let s = Shape {
            joined: true,
            dead_end: true,
            ..Default::default()
        };
        let straight = world(&s);
        let mut g = (**straight.graph.as_ref().unwrap()).clone();
        let e = &mut g.edges[TUNNEL];
        let y = e.points[0][1];
        // (As long as it was, for its heights.)
        e.points = vec![[400.0, y], [598.3, y], [598.3, y - 1.0], [597.6, y - 1.0]];
        let m = of(&g, &straight);
        let out = m.iter().find(|m| m.out > 0.0).unwrap();
        assert!(out.road[0].dir[0] > 0.99, "{:?}", out.road[0]);
        assert!(out.road[0].p[0] > 598.0);
        let ground = |x: f64, z: f64| straight.surface_height(x, z);
        let last = *super::super::probe(&g.edges[TUNNEL], &ground)
            .last()
            .unwrap();
        assert!(last.dir[0] > 0.99 && last.p[0] > 598.0, "{last:?}");
        // One that does not turn back is left as it is.
        let e = &straight.graph.as_ref().unwrap().edges[TUNNEL];
        let same = super::super::unhooked(e);
        assert!(matches!(same, std::borrow::Cow::Borrowed(_)));
    }

    /// Two tubes with 8 m of open road between them (Tenerife, 2026-12-26):
    /// the road in front of the second ends at the first one's roof; it went
    /// straight on there, and a wall stood across the lane in the tube.
    #[test]
    fn the_road_in_front_ends_at_the_next_roof() {
        let pkg = world(&Shape::default());
        let g = pkg.graph.as_ref().unwrap();
        let e = &g.edges[TUNNEL];
        let ground = |x: f64, z: f64| pkg.surface_height(x, z).map(|y| y + 20.0);
        let sec = |from, to, kind| Section { from, to, kind };
        let sections = [
            sec(0.0, 100.0, SectionKind::Bored),
            sec(100.0, 108.0, SectionKind::Open),
            sec(108.0, 240.0, SectionKind::Bored),
        ];
        let m = mouths(g, e, &sections, [None; 2], None, &ground);
        let between: Vec<_> = m
            .iter()
            .filter(|m| (100.0..=108.0).contains(&m.s))
            .collect();
        assert_eq!(between.len(), 2);
        for m in between {
            let last = m.road.last().unwrap().s;
            assert_eq!(m.on_road, m.road.len());
            assert!((1.0..=5.0).contains(&last), "{last}");
            assert!(m.approach_m() <= last);
        }
    }

    /// A road that climbs and turns off right at the portal: the floor lies
    /// under it everywhere between the walls.
    #[test]
    fn the_floor_lies_under_a_climbing_corner() {
        let s = Shape {
            joined: true,
            turn: 80.0,
            grade: 0.12,
            ..Shape::default()
        };
        let pkg = world(&s);
        for m in of(pkg.graph.as_ref().unwrap(), &pkg) {
            for x in m.road[..m.on_road].iter().take(8) {
                for l in [-1.0, -0.5, 0.0, 0.5, 1.0] {
                    let q = x.at(l * x.half);
                    let line = m.road[..m.on_road].iter().map(|x| (x.p, x.road_y));
                    let (y, off) = nearest_y(line, q).unwrap();
                    let floor = x.road_y - m.floor_drop(x.s);
                    assert!(off > x.half || floor < y - 0.1, "{} {l}: {floor} {y}", x.s);
                }
            }
        }
    }
}
