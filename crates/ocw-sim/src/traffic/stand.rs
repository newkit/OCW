//! How a parked car stands (spec 14 Phase 18, 18B *Parked cars stand on
//! the ground*): the drawn ground under its wheels, the plane it rests on,
//! and whether a car would be left there at all.
//!
//! **The drawn ground** ([`Site::height`]) is made of what both the server
//! and every client hold for the riders' physics: the road graph's strips
//! (profile, lean, junction surfaces), the verge beside them
//! ([`ocw_world::road_dress::verge`], the renderer's own) and the terrain
//! ([`ocw_world::ground::GroundMap`], the same triangles as the terrain
//! mesh); the highest of them counts. So the check runs in the simulation,
//! once for everybody: nobody hides a car another one collides with.
//!
//! **The plane** ([`settle`]) is fitted through the four tyres' contacts,
//! with the wheels of the model that is drawn ([`Wheels::of`]).
//!
//! **The limits** a spot must keep are the constants here, all in one place.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use ocw_world::RoadNetwork;
use ocw_world::graph::PROFILE_STEP_M;
use ocw_world::ground::Cover;
use ocw_world::junction::{cumulative_lengths, frame_at, side_pos};
use ocw_world::package::ROAD_LIFT_M;

use super::rules::VehicleClass;

/// The steepest slope along the car (rise over run). A parking brake has
/// to hold a car on 20 % (UN regulation 13-H): steeper, nobody relies on it.
pub const MAX_ALONG: f64 = 0.20;
/// The most a car leans sideways (rise over run, about 6°): roads fall
/// 2.5 – 8 % across, half on a verge adds a little; beyond, the doors fall
/// open or shut and drivers look for another place. (A car tips over only
/// far beyond: its centre of mass is 0.55 m up between wheels 1.6 m apart.)
pub const MAX_ACROSS: f64 = 0.10;
/// A tyre is never farther than this from the ground (m): how far the four
/// contacts may lie off one plane (the drawn car has no springs).
pub const MAX_GAP_M: f64 = 0.015;
/// Ground this high above the wheels' plane under the body touches it (m;
/// cars have 0.12 – 0.17 m of ground clearance).
pub const CLEARANCE_M: f64 = 0.10;
/// Round the body (m) …
pub const MARGIN_M: f64 = 0.25;
/// … the ground lies no more than this below the wheels' plane (m: a
/// ditch, a bank, the edge of a wall or a bridge) …
pub const MAX_DROP_M: f64 = 0.25;
/// … and rises no more than this above it (m: the foot of a slope, a wall).
pub const MAX_RISE_M: f64 = 0.25;
/// Where the terrain lies deeper than this under a road's middle (m), the
/// road is on a bridge or a structure (it is settled 0.1 – 0.3 m under a
/// road on the ground).
pub const DECK_M: f64 = 0.8;
/// A junction surface is looked for this close to a road's ends (m).
const JUNCTION_REACH_M: f64 = 60.0;
/// The widest verge (m).
const VERGE_MAX_M: f64 = 2.65;
/// A verge's width depends on its rows up to this far along the road (m):
/// four rows' smoothing and as far as a narrow row holds others back.
pub const ROWS_REACH_M: f64 = 28.0;
/// Where the verge's outer edge turns by more than this between two rows
/// (rad), the renderer rounds it off (`ocw_render::road_mesh`:
/// 0.3 m pieces on a radius of 1.5 m): nobody parks on the verge there.
const VERGE_TURN: f64 = 0.18;
/// No tyre stands on ground this close to the rounded verge of a tight
/// bend or a junction (m from its outer edge).
const ROUNDED_M: f64 = 0.35;
/// Half a tyre's width (m).
const TYRE_HALF_M: f64 = 0.11;

/// The body shape of a car, drawn from its look seed (hatchbacks, saloons
/// and SUVs 4 : 4 : 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CarShape {
    Hatchback,
    Saloon,
    Suv,
}

impl CarShape {
    pub fn of(look: u32) -> Self {
        match mix(look, 0x5EED) % 10 {
            0..=3 => Self::Hatchback,
            4..=7 => Self::Saloon,
            _ => Self::Suv,
        }
    }
}

/// A 32-bit mix (a seed and a salt → well spread bits).
pub fn mix(a: u32, salt: u32) -> u32 {
    let mut x = a ^ salt.wrapping_mul(0x9E37_79B9);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^ (x >> 16)
}

/// Where a parked vehicle's wheels are (m), as its model file has them (a
/// test in `ocw-render` compares them).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wheels {
    /// Half the wheelbase and half the track.
    pub half_base: f64,
    pub half_track: f64,
    /// The middle between the axles behind the middle of the body.
    pub back: f64,
}

impl Wheels {
    pub fn of(class: VehicleClass, look: u32) -> Self {
        let w = |half_base, half_track, back| Self {
            half_base,
            half_track,
            back,
        };
        match (class, CarShape::of(look)) {
            (VehicleClass::Van, _) => w(1.7, 0.92, 0.08),
            (_, CarShape::Hatchback) => w(1.275, 0.8, 0.025),
            (_, CarShape::Saloon) => w(1.425, 0.825, 0.03),
            (_, CarShape::Suv) => w(1.375, 0.85, 0.005),
        }
    }
}

/// The plane a parked car rests on: the rise per metre along its heading
/// and per metre to its right (through the ground under its centre).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Stand {
    pub along: f64,
    pub across: f64,
}

/// Why no car is left at a spot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Refusal {
    /// The ground there is not loaded (yet), or the world ends.
    NoGround,
    /// Another road, a path or a solid of the world.
    Taken,
    Steep,
    Leaning,
    /// The four wheels do not stand in one plane.
    Uneven,
    /// The body would touch the ground.
    Bottoms,
    /// Over a ditch, a bank or the edge of a wall.
    Edge,
    /// Against a slope or a wall.
    Bank,
    Bridge,
    /// On a junction or the corner beside it.
    Junction,
    /// On the verge of a tight bend.
    Bend,
    Water,
}

/// What of an edge the ground is made of.
struct Strip {
    cum: Vec<f64>,
    half: f64,
    /// Its verge, left and right, once a car stands beside it.
    verge: OnceLock<[Vec<Row>; 2]>,
}

impl Strip {
    fn len(&self) -> f64 {
        self.cum.last().copied().unwrap_or(0.0)
    }
}

/// The strips used while a cell is placed.
#[derive(Default)]
pub struct Strips(HashMap<usize, Arc<Strip>>);

impl Strips {
    fn get(&mut self, net: &RoadNetwork, e: usize) -> Arc<Strip> {
        self.0
            .entry(e)
            .or_insert_with(|| {
                let edge = net.edge(e);
                Arc::new(Strip {
                    cum: cumulative_lengths(&edge.points),
                    half: edge.width_m / 2.0,
                    verge: OnceLock::new(),
                })
            })
            .clone()
    }
}

/// The nearest point of a polyline: (distance, metres along).
fn nearest(points: &[[f64; 2]], cum: &[f64], p: [f64; 2]) -> (f64, f64) {
    let mut best = (f64::INFINITY, 0.0);
    for (k, w) in points.windows(2).enumerate() {
        let ab = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
        let len2 = ab[0] * ab[0] + ab[1] * ab[1];
        let t = if len2 > 0.0 {
            (((p[0] - w[0][0]) * ab[0] + (p[1] - w[0][1]) * ab[1]) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let d = (w[0][0] + ab[0] * t - p[0]).hypot(w[0][1] + ab[1] * t - p[1]);
        if d < best.0 {
            best = (d, cum[k] + (cum[k + 1] - cum[k]) * t);
        }
    }
    best
}

/// A road strip near a spot.
struct Near {
    e: usize,
    strip: Arc<Strip>,
    /// Its lean at two places along it (s, lean), straight between them.
    lean: [(f64, f64); 2],
    /// Whether a junction's surface reaches it here.
    junction: bool,
}

impl Near {
    fn lean_at(&self, s: f64) -> f64 {
        let [(s0, l0), (s1, l1)] = self.lean;
        if s1 - s0 < 1e-6 {
            return l0;
        }
        l0 + (l1 - l0) * ((s - s0) / (s1 - s0)).clamp(0.0, 1.0)
    }
}

/// A row of a strip's verge as the renderer meshes it: every
/// [`PROFILE_STEP_M`] and at every bend.
#[derive(Clone, Copy)]
struct Row {
    s: f64,
    /// The road's drawn edge, and the direction out.
    edge: [f64; 3],
    out: [f64; 2],
    width: f64,
    outer_y: f64,
    /// The terrain is there.
    known: bool,
    /// The road bends so tightly that the drawn outer edge is rounded off.
    bend: bool,
}

/// The drawn ground round one spot.
pub struct Site<'a> {
    net: &'a RoadNetwork,
    near: Vec<Near>,
    /// Where nothing else is known (a world without its ground): level.
    level: f64,
}

impl<'a> Site<'a> {
    /// The ground within `reach` metres of `c`; `level` where the world
    /// has no ground at all (old packages, tests).
    pub fn new(
        net: &'a RoadNetwork,
        strips: &mut Strips,
        c: [f64; 2],
        reach: f64,
        level: f64,
    ) -> Self {
        let (g, js) = (net.graph(), net.junctions());
        let mut site = Self {
            net,
            near: Vec::new(),
            level,
        };
        for e in net.edges_near(c, reach + 12.0) {
            let edge = net.edge(e);
            if edge.tunnel || edge.points.len() < 2 {
                continue;
            }
            let strip = strips.get(net, e);
            let (d, s) = nearest(&edge.points, &strip.cum, c);
            if d >= strip.half + VERGE_MAX_M + reach {
                continue;
            }
            let len = strip.len();
            let ends = [(s - reach).max(0.0), (s + reach).min(len)];
            let junction = [ends[0], s, ends[1]].iter().any(|&s| {
                (s < JUNCTION_REACH_M || s > len - JUNCTION_REACH_M)
                    && js
                        .drawn_height(g, e, s, frame_at(&edge.points, &strip.cum, s).0)
                        .is_some()
            });
            site.near.push(Near {
                e,
                lean: ends.map(|s| (s, js.lean_at(g, e, s))),
                strip,
                junction,
            });
        }
        site
    }

    /// The verge of strip `e` on `side` (−1 left, +1 right), its rows as
    /// `ocw_render::road_mesh` makes them.
    fn verge(&self, e: usize, strip: &Strip, side: f64) -> Vec<Row> {
        let (edge, len) = (self.net.edge(e), strip.len());
        let mut at: Vec<f64> = (0..=(len / PROFILE_STEP_M).ceil() as usize)
            .map(|k| (k as f64 * PROFILE_STEP_M).min(len))
            .chain(strip.cum.iter().copied())
            .collect();
        at.sort_by(f64::total_cmp);
        at.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        let mut rows: Vec<Row> = at
            .into_iter()
            .map(|s| {
                // Mitred at a bend.
                let (c, f0) = frame_at(&edge.points, &strip.cum, (s - 0.01).max(0.0));
                let (c1, f1) = frame_at(&edge.points, &strip.cum, (s + 0.01).min(len));
                let c = [(c[0] + c1[0]) / 2.0, (c[1] + c1[1]) / 2.0];
                let f = ocw_world::network::unit([f0[0] + f1[0], f0[1] + f1[1]]);
                let r = side_pos(f);
                let out = [r[0] * side, r[1] * side];
                let mitre = 1.0 / (f[0] * f0[0] + f[1] * f0[1]).max(0.5);
                let q = [
                    c[0] + out[0] * strip.half * mitre,
                    c[1] + out[1] * strip.half * mitre,
                ];
                let y = self.edge_top(e, strip, s, q);
                Row {
                    s,
                    edge: [q[0], y, q[1]],
                    out,
                    width: 0.0,
                    outer_y: y,
                    known: false,
                    bend: false,
                }
            })
            .collect();
        let n = rows.len();
        // Square to the drawn edge between its neighbours.
        for i in 1..n.saturating_sub(1) {
            let (a, b) = (rows[i - 1].edge, rows[i + 1].edge);
            let d = ocw_world::network::unit([b[0] - a[0], b[2] - a[2]]);
            let (nrm, o) = (side_pos(d), rows[i].out);
            let dot = nrm[0] * o[0] + nrm[1] * o[1];
            if dot.abs() > 0.5 {
                rows[i].out = [nrm[0] * dot.signum(), nrm[1] * dot.signum()];
            }
        }
        let natural = |r: &Row, width: Option<f32>| {
            ocw_world::road_dress::verge(
                0.0,
                |x| {
                    let p = [
                        r.edge[0] + r.out[0] * f64::from(x),
                        r.edge[2] + r.out[1] * f64::from(x),
                    ];
                    self.terrain(p).ok()?.map(|h| (h - r.edge[1]) as f32)
                },
                0.0,
                width,
            )
        };
        let found: Vec<bool> = rows.iter().map(|r| natural(r, None).is_some()).collect();
        let mut w: Vec<f32> = rows
            .iter()
            .map(|r| natural(r, None).map_or(0.0, |v| v.width))
            .collect();
        // It widens by so much per metre at most, and runs on smoothly.
        let mut cum = vec![0.0f32; n];
        for i in 1..n {
            let (a, b) = (rows[i - 1].edge, rows[i].edge);
            cum[i] = cum[i - 1] + (a[0] - b[0]).hypot(a[2] - b[2]) as f32;
        }
        let widen = ocw_world::road_dress::VERGE_WIDEN;
        for i in 1..n.saturating_sub(1) {
            w[i] = w[i].min(w[i - 1] + widen * (cum[i] - cum[i - 1]));
        }
        for i in (1..n.saturating_sub(1)).rev() {
            w[i] = w[i].min(w[i + 1] + widen * (cum[i + 1] - cum[i]));
        }
        ocw_world::road_dress::smooth_verge(&cum, &mut w);
        for i in 0..n {
            let s = rows[i].s;
            let near = |j: &usize| (rows[*j].s - s).abs() <= ROWS_REACH_M;
            let known = found[i]
                && (0..i).rev().take_while(near).all(|j| found[j])
                && (i..n).take_while(near).all(|j| found[j]);
            if known && let Some(v) = natural(&rows[i], Some(w[i])) {
                let r = &mut rows[i];
                r.known = true;
                r.width = f64::from(v.width);
                r.outer_y = r.edge[1] + f64::from(v.outer_y);
            }
        }
        let outer = |r: &Row| {
            [
                r.edge[0] + r.out[0] * r.width,
                r.edge[2] + r.out[1] * r.width,
            ]
        };
        // Each row against the rows at least a metre before and after it
        // (a bend's point and a row 10 cm on make no corner of their own);
        // the rounding moves only the row itself.
        let outers: Vec<[f64; 2]> = rows.iter().map(outer).collect();
        let away = |i: usize, j: usize| {
            let (p, q) = (outers[i], outers[j]);
            (p[0] - q[0]).hypot(p[1] - q[1]) >= 1.0
        };
        for i in 1..n.saturating_sub(1) {
            let (Some(h), Some(j)) = (
                (0..i).rev().find(|&h| away(h, i)),
                (i + 1..n).find(|&j| away(i, j)),
            ) else {
                continue;
            };
            let (a, b, c) = (outers[h], outers[i], outers[j]);
            let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
            let turn = (u[0] * v[1] - u[1] * v[0]).atan2(u[0] * v[0] + u[1] * v[1]);
            if turn.abs() > VERGE_TURN {
                rows[i].bend = true;
            }
        }
        rows
    }

    /// The surface of edge `e`'s strip at `p`, `s` metres along it.
    fn edge_top(&self, e: usize, strip: &Strip, s: f64, p: [f64; 2]) -> f64 {
        let (edge, js, g) = (self.net.edge(e), self.net.junctions(), self.net.graph());
        let len = strip.len();
        if (s < JUNCTION_REACH_M || s > len - JUNCTION_REACH_M)
            && let Some(h) = js.drawn_height(g, e, s, p)
        {
            return h + ROAD_LIFT_M;
        }
        let (c, fwd) = frame_at(&edge.points, &strip.cum, s);
        let right = side_pos(fwd);
        let lateral = (p[0] - c[0]) * right[0] + (p[1] - c[1]) * right[1];
        edge.height_at(s).unwrap_or(0.0) + js.lean_at(g, e, s) * lateral + ROAD_LIFT_M
    }

    /// The surface of strip `near` at `p`, `s` metres along it, as drawn.
    fn strip_top(&self, near: &Near, s: f64, p: [f64; 2]) -> f64 {
        let edge = self.net.edge(near.e);
        if near.junction
            && let Some(h) = self
                .net
                .junctions()
                .drawn_height(self.net.graph(), near.e, s, p)
        {
            return h + ROAD_LIFT_M;
        }
        let (c, fwd) = frame_at(&edge.points, &near.strip.cum, s);
        let right = side_pos(fwd);
        let lateral = (p[0] - c[0]) * right[0] + (p[1] - c[1]) * right[1];
        edge.height_at(s).unwrap_or(0.0) + near.lean_at(s) * lateral + ROAD_LIFT_M
    }

    /// The terrain at `p`; `Err` where its tile is not there.
    fn terrain(&self, p: [f64; 2]) -> Result<Option<f64>, Refusal> {
        match self.net.ground() {
            None => Ok(None),
            Some(g) => g.height(p[0], p[1]).map(Some).ok_or(Refusal::NoGround),
        }
    }

    /// The drawn ground at `p`: the highest of the terrain, the roads and
    /// their verges.
    pub fn height(&self, p: [f64; 2]) -> Result<f64, Refusal> {
        let mut top = self.terrain(p)?.unwrap_or(f64::NEG_INFINITY);
        for near in &self.near {
            let points = &self.net.edge(near.e).points;
            let half = near.strip.half;
            let (d, s) = nearest(points, &near.strip.cum, p);
            if d <= half {
                top = top.max(self.strip_top(near, s, p));
                continue;
            }
            // Without a ground the road goes on level beside it.
            if self.net.ground().is_none() {
                top = top.max(self.strip_top(near, s, p));
                continue;
            }
            if d > half + VERGE_MAX_M {
                continue;
            }
            let Some((a, b, on_right)) = self.rows(near, s, p) else {
                continue;
            };
            if !(a.known && b.known) {
                return Err(Refusal::NoGround);
            }
            let t = if b.s - a.s > 1e-6 {
                (s - a.s) / (b.s - a.s)
            } else {
                0.0
            };
            // The two triangles between the rows: split from the first
            // row's outer point on the right, from the second's on the left.
            let (t, a, b) = if on_right { (t, a, b) } else { (1.0 - t, b, a) };
            let x = d - half;
            let lip = f64::from(ocw_world::road_dress::SHOULDER_STEP_M);
            let (la, lb) = (a.edge[1] - lip, b.edge[1] - lip);
            // Across at `t`, the split lies this far out.
            let split = a.width * (1.0 - t);
            let h = if x <= split {
                let y = la + (lb - la) * t;
                let ys = a.outer_y + (lb - a.outer_y) * t;
                y + (ys - y) * (x / split.max(1e-9))
            } else {
                let w = a.width + (b.width - a.width) * t;
                if x > w {
                    continue;
                }
                let ys = a.outer_y + (lb - a.outer_y) * t;
                let yo = a.outer_y + (b.outer_y - a.outer_y) * t;
                ys + (yo - ys) * ((x - split) / (w - split).max(1e-9))
            };
            top = top.max(h);
        }
        Ok(if top.is_finite() {
            top
        } else {
            self.level + ROAD_LIFT_M
        })
    }

    /// The verge's rows before and after `s` on `p`'s side of a strip, and
    /// whether that is its right.
    fn rows<'n>(&self, near: &'n Near, s: f64, p: [f64; 2]) -> Option<(&'n Row, &'n Row, bool)> {
        let (c, fwd) = frame_at(&self.net.edge(near.e).points, &near.strip.cum, s);
        let right = side_pos(fwd);
        let on_right = (p[0] - c[0]) * right[0] + (p[1] - c[1]) * right[1] > 0.0;
        let verge = near
            .strip
            .verge
            .get_or_init(|| [-1.0, 1.0].map(|side| self.verge(near.e, &near.strip, side)));
        let rows = &verge[usize::from(on_right)];
        let i = rows.partition_point(|r| r.s <= s).max(1);
        Some((rows.get(i - 1)?, rows.get(i).or(rows.last())?, on_right))
    }

    /// Whether a tyre at `p` stands beside a road where its verge is
    /// rounded: at a junction's corner or in a tight bend.
    fn rounded(&self, p: [f64; 2]) -> Option<Refusal> {
        self.net.ground()?;
        let (g, js) = (self.net.graph(), self.net.junctions());
        for near in &self.near {
            let (d, s) = nearest(&self.net.edge(near.e).points, &near.strip.cum, p);
            let x = d - near.strip.half;
            if x <= 0.0 || x > VERGE_MAX_M + ROUNDED_M {
                continue;
            }
            let Some((a, b, _)) = self.rows(near, s, p) else {
                continue;
            };
            if x > a.width.max(b.width) + ROUNDED_M {
                continue;
            }
            if a.bend || b.bend {
                return Some(Refusal::Bend);
            }
            let len = near.strip.len();
            if s < JUNCTION_REACH_M || s > len - JUNCTION_REACH_M {
                // A row beyond the surface's end the verges meet.
                let end = |m: f64, reach: f64| reach > 0.0 && m < reach + PROFILE_STEP_M;
                let [r0, r1] = js.reach(g, near.e);
                let place = [-PROFILE_STEP_M, 0.0, PROFILE_STEP_M].iter().any(|o| {
                    let s = (s + o).clamp(0.0, len);
                    let c = frame_at(&self.net.edge(near.e).points, &near.strip.cum, s).0;
                    js.place_height(g, near.e, s, c).is_some()
                });
                if end(s, r0) || end(len - s, r1) || place {
                    return Some(Refusal::Junction);
                }
            }
        }
        None
    }

    /// Whether `p` is on a bridge deck or a junction surface, or in water.
    fn unfit(&self, p: [f64; 2]) -> Option<Refusal> {
        let (g, js) = (self.net.graph(), self.net.junctions());
        let mut on_road = false;
        for Near { e, strip, .. } in &self.near {
            let edge = self.net.edge(*e);
            let (d, s) = nearest(&edge.points, &strip.cum, p);
            on_road |= d <= strip.half;
            let len = strip.len();
            if (s < JUNCTION_REACH_M || s > len - JUNCTION_REACH_M) && js.in_junction(g, *e, s, p) {
                return Some(Refusal::Junction);
            }
            if d <= strip.half + MARGIN_M {
                let (c, _) = frame_at(&edge.points, &strip.cum, s);
                if edge.bridge
                    || self
                        .terrain(c)
                        .ok()
                        .flatten()
                        .is_some_and(|t| edge.height_at(s).unwrap_or(0.0) - t > DECK_M)
                {
                    return Some(Refusal::Bridge);
                }
            }
        }
        (!on_road
            && self
                .net
                .ground()
                .is_some_and(|m| m.cover(p[0], p[1]) == Some(Cover::Water)))
        .then_some(Refusal::Water)
    }
}

/// Sets a car with its middle at `c` and its front to `heading` on the
/// ground: the ground's height under its centre (as the road profile: the
/// drawn surface less [`ROAD_LIFT_M`]) and the plane it rests on, or why no
/// car stands there. `half`: half its length and width.
pub fn settle(
    site: &Site<'_>,
    c: [f64; 2],
    heading: [f64; 2],
    half: [f64; 2],
    wheels: Wheels,
) -> Result<(f64, Stand), Refusal> {
    let right = side_pos(heading);
    let at = |a: f64, r: f64| {
        [
            c[0] + heading[0] * a + right[0] * r,
            c[1] + heading[1] * a + right[1] * r,
        ]
    };
    // Front right, front left, rear right, rear left.
    let feet = [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)]
        .map(|(f, r)| (f * wheels.half_base - wheels.back, r * wheels.half_track));
    // The plane through four contacts, and how far they lie off it.
    let fit = |h: [f64; 4]| {
        let along = (h[0] + h[1] - h[2] - h[3]) / (4.0 * wheels.half_base);
        let across = (h[0] + h[2] - h[1] - h[3]) / (4.0 * wheels.half_track);
        let mid = (h[0] + h[1] + h[2] + h[3]) / 4.0;
        let gap = (h[0] - h[1] - h[2] + h[3]).abs() / 4.0;
        (mid + along * wheels.back, Stand { along, across }, gap)
    };
    // A tyre stands on the highest ground across its width (a road's edge),
    // seen from the car's own lean.
    let mut across = [[0.0; 3]; 4];
    for (h, (a, r)) in across.iter_mut().zip(feet) {
        for (x, t) in h.iter_mut().zip([-TYRE_HALF_M, 0.0, TYRE_HALF_M]) {
            *x = site.height(at(a, r + t))?;
        }
    }
    let mut lean = fit(across.map(|h| h[1])).1.across;
    for _ in 0..2 {
        lean = fit(across.map(|h| contact(h, lean))).1.across;
    }
    let (y, stand, gap) = fit(across.map(|h| contact(h, lean)));
    if stand.along.abs() > MAX_ALONG {
        return Err(Refusal::Steep);
    }
    if stand.across.abs() > MAX_ACROSS {
        return Err(Refusal::Leaning);
    }
    if gap > MAX_GAP_M {
        return Err(Refusal::Uneven);
    }
    if let Some(r) = feet.iter().find_map(|&(a, r)| site.rounded(at(a, r))) {
        return Err(r);
    }
    // Under and round the body.
    let over = |a: f64, r: f64| -> Result<f64, Refusal> {
        Ok(site.height(at(a, r))? - (y + stand.along * a + stand.across * r))
    };
    for a in [-1.0, -0.5, 0.0, 0.5, 1.0] {
        for r in [-1.0, 0.0, 1.0] {
            if over(a * half[0], r * half[1])? > CLEARANCE_M {
                return Err(Refusal::Bottoms);
            }
        }
    }
    let (l, w) = (half[0] + MARGIN_M, half[1] + MARGIN_M);
    for (a, r) in [
        (l, w),
        (l, 0.0),
        (l, -w),
        (0.0, w),
        (0.0, -w),
        (-l, w),
        (-l, 0.0),
        (-l, -w),
    ] {
        let d = over(a, r)?;
        if d < -MAX_DROP_M {
            return Err(Refusal::Edge);
        }
        if d > MAX_RISE_M {
            return Err(Refusal::Bank);
        }
    }
    for (a, r) in [(half[0], half[1]), (half[0], -half[1])] {
        for s in [1.0, -1.0] {
            if let Some(r) = site.unfit(at(a * s, r)) {
                return Err(r);
            }
        }
    }
    Ok((y - ROAD_LIFT_M, stand))
}

/// The height of a tyre's middle on the ground `h` across its width when
/// the car leans by `lean` to the right.
fn contact(h: [f64; 3], lean: f64) -> f64 {
    (h[0] + TYRE_HALF_M * lean)
        .max(h[1])
        .max(h[2] - TYRE_HALF_M * lean)
}
