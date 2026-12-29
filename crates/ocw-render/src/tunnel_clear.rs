//! The clear rooms beside a tunnel (spec 4.8.6 *Rule: nothing obstructs the
//! road*, *Tunnels that split and join*). OSM draws a tunnel that splits as
//! ways lying in each other for a hundred metres and more; each was drawn
//! as a whole tube with its frame, so the wall of the one, and at its end
//! its portal, stood on the lane of the other (Andorra, the fork at
//! `-9095, 7552`, 2026-12-28: 1,267 m² of wall over two carriageways). Here
//! whatever a tunnel draws beside its floor is cut out of the inside of
//! every other tunnel and out of the clear profile of every open road: two
//! tubes in each other are one cave with the outline of both.
//!
//! [`crate::tunnel::PackageTunnel`] holds its rooms, so both apps and every
//! check see the same meshes.

use bevy::math::DVec3;
use ocw_world::graph::RoadGraph;
use ocw_world::package::WorldPackage;
use ocw_world::tunnels as tn;
use ocw_world::tunnels::mouth::Next;
use ocw_world::tunnels::space::{Roof, Volume};

use crate::package::MeshArrays;

/// The walls of two tubes that lie on each other both stay (m).
const SHRINK_M: f64 = 0.01;
/// What hangs under a ceiling stays with it where the other tube's is this
/// little higher (m).
pub const HUNG_M: f64 = 0.3;
/// A room begins this far under its road (m): no low edge is left over it,
/// and what goes on in the ground stays.
const UNDER_M: f64 = 0.05;
/// And goes on over the headroom this far (m): the surface lies a little
/// over its road's height.
const OVER_M: f64 = 0.05;
/// So near the height of its own road a level face is the floor (m).
const FLOOR_M: f64 = 0.12;
/// Beside a tunnel its rooms are looked for this far (m): the frame, the
/// walls in front of it.
const REACH_M: f64 = 6.0;
/// The way a tunnel goes on as may turn off right at its portal, and others
/// meet it there: so far from its end (m) that is its own road.
const TURNS_M: f64 = 15.0;
/// A way this far over the tunnel's road crosses over it (m) …
const CROSSES_M: f64 = 2.2;
/// … and its room begins this far over it (m): the walls before a portal
/// hold the ground beside that way and end a hand over it.
const CROSSED_OVER_M: f64 = 0.12;
/// A tunnel's floor this little over its own strip ends there (m).
const OWN_OVER_M: f64 = 0.2;
/// Nothing stands closer to another way's carriageway than this (m).
const BESIDE_M: f64 = 0.15;
/// Where a floor is cut its edge is closed so far down (m).
const EDGE_M: f64 = 0.1;
/// Pieces smaller than this are dropped (m²).
const LEAST_M2: f64 = 1e-6;
/// And the triangles of a piece thinner than this (m): cut along a line
/// that two rooms share they were hairs over the road.
const THIN_M: f64 = 1e-3;

/// A straight piece of a clear room: a convex prism.
#[derive(Debug, Clone, PartialEq)]
pub struct Room {
    a: [f64; 2],
    /// Unit direction, length; the road's height at `a` and its slope.
    dir: [f64; 2],
    len: f64,
    y: f64,
    slope: f64,
    /// Its outline across (to the right, over the road), counterclockwise.
    outline: Vec<[f64; 2]>,
}

/// Inside where `n · p <= d`.
#[derive(Clone, Copy)]
struct Plane {
    n: DVec3,
    d: f64,
}

impl Room {
    fn new(v: &Volume, outline: Vec<[f64; 2]>) -> Option<Self> {
        let d = [v.b[0] - v.a[0], v.b[1] - v.a[1]];
        let len = d[0].hypot(d[1]);
        (len > 1e-3).then(|| Self {
            a: v.a,
            dir: [d[0] / len, d[1] / len],
            len,
            y: v.ya,
            slope: (v.yb - v.ya) / len,
            outline,
        })
    }

    /// The inside of a tunnel's piece as drawn; `None` for the cut in front
    /// of a portal.
    fn tube(v: &Volume) -> Option<Self> {
        let h = v.half - SHRINK_M;
        let mut o = vec![[-h, -UNDER_M], [h, -UNDER_M]];
        match v.roof {
            Roof::Sky => return None,
            Roof::Flat(r) => o.extend([[h, r - SHRINK_M], [-h, r - SHRINK_M]]),
            Roof::Arch => {
                // (The chords of the drawn vault.)
                const N: usize = 14;
                o.extend((0..=N).map(|k| {
                    let a = std::f64::consts::PI * k as f64 / N as f64;
                    let up = (tn::CROWN_M - tn::WALL_M) * a.sin();
                    [h * a.cos(), tn::WALL_M + up - SHRINK_M]
                }));
            }
        }
        Self::new(v, o)
    }

    /// The profile over a carriageway's piece, from `low` to `high` over it.
    fn lane(v: &Volume, low: f64, high: f64) -> Option<Self> {
        let h = v.half;
        Self::new(v, vec![[-h, low], [h, low], [h, high], [-h, high]])
    }

    /// Longer by `from` and `to` metres.
    fn longer(&mut self, from: f64, to: f64) {
        for k in 0..2 {
            self.a[k] -= self.dir[k] * from;
        }
        self.y -= self.slope * from;
        self.len += from + to;
    }

    /// Moved by a rigid frame.
    pub fn framed(mut self, f: &ocw_world::world_set::Frame) -> Self {
        self.a = f.apply(self.a);
        self.dir = f.turn(self.dir);
        self
    }

    /// Its planes, `less` metres inside its walls and roof.
    fn planes(&self, less: f64) -> Vec<Plane> {
        let along = DVec3::new(self.dir[0], 0.0, self.dir[1]);
        let right = DVec3::new(-self.dir[1], 0.0, self.dir[0]);
        let a = DVec3::new(self.a[0], self.y, self.a[1]);
        let up = DVec3::Y - along * self.slope;
        let mut out = vec![
            Plane {
                n: -along,
                d: -along.dot(a),
            },
            Plane {
                n: along,
                d: along.dot(a) + self.len,
            },
        ];
        let n = self.outline.len();
        for i in 0..n {
            let (p, q) = (self.outline[i], self.outline[(i + 1) % n]);
            let (dl, dh) = (q[0] - p[0], q[1] - p[1]);
            let l = dl.hypot(dh);
            if l < 1e-6 {
                continue;
            }
            // Counterclockwise: outwards is to the right of the way round.
            let (nl, nh) = (dh / l, -dl / l);
            let normal = right * nl + up * nh;
            let less = if nh < -0.5 { 0.0 } else { less };
            out.push(Plane {
                n: normal,
                d: normal.dot(a) + nl * p[0] + nh * p[1] - less,
            });
        }
        out
    }

    fn bounds(&self) -> [DVec3; 2] {
        let mut lo = DVec3::INFINITY;
        let mut hi = DVec3::NEG_INFINITY;
        for s in [0.0, self.len] {
            for [l, h] in &self.outline {
                let p = DVec3::new(
                    self.a[0] + self.dir[0] * s - self.dir[1] * l,
                    self.y + self.slope * s + h,
                    self.a[1] + self.dir[1] * s + self.dir[0] * l,
                );
                lo = lo.min(p);
                hi = hi.max(p);
            }
        }
        [lo, hi]
    }
}

/// A piece of a square's surface with the room over it.
#[derive(Debug, Clone, PartialEq)]
pub struct Slab {
    /// Its corners, seen from above against the clock.
    p: [DVec3; 3],
    /// Its room, over the surface (m).
    low: f64,
    high: f64,
}

impl Slab {
    fn new(mut p: [DVec3; 3], low: f64, high: f64) -> Option<Self> {
        let n = (p[1] - p[0]).cross(p[2] - p[0]);
        if n.y.abs() < 1e-3 {
            return None;
        }
        if n.y < 0.0 {
            p.swap(1, 2);
        }
        Some(Self { p, low, high })
    }

    fn framed(mut self, f: &ocw_world::world_set::Frame) -> Self {
        for q in &mut self.p {
            let [x, z] = f.apply([q.x, q.z]);
            (q.x, q.z) = (x, z);
        }
        self
    }

    fn planes(&self, less: f64) -> Vec<Plane> {
        let [a, b, c] = self.p;
        let n = (b - a).cross(c - a);
        let up = n / n.y;
        let mut out = vec![
            Plane {
                n: -up,
                d: -up.dot(a) - self.low,
            },
            Plane {
                n: up,
                d: up.dot(a) + self.high - less,
            },
        ];
        for (p, q) in [(a, b), (b, c), (c, a)] {
            let out_of = (q - p).cross(DVec3::Y).normalize_or_zero();
            out.push(Plane {
                n: out_of,
                d: out_of.dot(p),
            });
        }
        out
    }

    fn bounds(&self) -> [DVec3; 2] {
        let [a, b, c] = self.p;
        [
            a.min(b).min(c) + DVec3::Y * self.low,
            a.max(b).max(c) + DVec3::Y * self.high,
        ]
    }
}

/// Where volume `v` goes on in `next` at a bend, half the bend's gap on its
/// outer side (m).
fn gap(v: &Volume, next: &Volume) -> f64 {
    let d = |v: &Volume| {
        let d = [v.b[0] - v.a[0], v.b[1] - v.a[1]];
        let l = d[0].hypot(d[1]).max(1e-9);
        [d[0] / l, d[1] / l]
    };
    let (p, q) = (d(v), d(next));
    let cos = (p[0] * q[0] + p[1] * q[1]).clamp(-1.0, 1.0);
    let joined = (v.b[0] - next.a[0]).hypot(v.b[1] - next.a[1]) < 0.01;
    match joined && cos > 0.5 {
        true => v.half * (cos.acos() / 2.0).tan(),
        false => 0.0,
    }
}

fn rooms_of(volumes: &[Volume], room: &dyn Fn(&Volume) -> Option<Room>, out: &mut Vec<Room>) {
    for (i, v) in volumes.iter().enumerate() {
        let Some(mut r) = room(v) else {
            continue;
        };
        let before = i.checked_sub(1).map_or(0.0, |k| gap(&volumes[k], v));
        let after = volumes.get(i + 1).map_or(0.0, |n| gap(v, n));
        r.longer(before, after);
        out.push(r);
    }
}

/// What the ways beside a tunnel need.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rooms {
    /// The insides of the other tunnels.
    pub tubes: Vec<Room>,
    /// The carriageways of all other ways up to their headroom, in tunnels
    /// and in the open.
    pub lanes: Vec<Room>,
    /// The squares beside it and over it, but for those at its own ends.
    pub squares: Vec<Slab>,
    /// The road strips on the tunnel's own open stretches: its floor ends
    /// where they do.
    pub own: Vec<Room>,
    /// Its own carriageway at a sharp bend: the lining of the way on from
    /// there lies over it.
    pub bends: Vec<Room>,
}

impl Rooms {
    pub fn is_empty(&self) -> bool {
        self.tubes.is_empty()
            && self.lanes.is_empty()
            && self.squares.is_empty()
            && self.own.is_empty()
            && self.bends.is_empty()
    }

    /// Moved by a rigid frame.
    pub fn framed(self, f: &ocw_world::world_set::Frame) -> Self {
        let all = |v: Vec<Room>| v.into_iter().map(|r| r.framed(f)).collect();
        Self {
            tubes: all(self.tubes),
            lanes: all(self.lanes),
            squares: (self.squares.into_iter()).map(|q| q.framed(f)).collect(),
            own: all(self.own),
            bends: all(self.bends),
        }
    }

    /// To cut walls with: all of them, `less` metres inside.
    pub fn cutter(&self, less: f64) -> Cutter {
        let all = self.tubes.iter().chain(&self.lanes).chain(&self.bends);
        Cutter::new(all, less).and(&self.squares, less)
    }

    /// The same of the other ways' roads alone: what a floor is cut with.
    pub fn roads(&self) -> Cutter {
        Cutter::roads_of([self])
    }
}

/// The road a tunnel's floor carries.
pub struct OwnRoad {
    /// Points of its middle: x, height, z.
    road: Vec<DVec3>,
    /// A little under and over its carriageway.
    pub over: Cutter,
    /// The carriageway itself with its closed edge ([`EDGE_M`]).
    slab: Cutter,
}

impl OwnRoad {
    pub fn of(t: &crate::tunnel::PackageTunnel) -> Self {
        let point = |x: &tn::AxisSample| DVec3::new(x.p[0], x.road_y, x.p[1]);
        let (mut out, mut slab) = (Vec::new(), Vec::new());
        let mut road = Vec::new();
        let lines = std::iter::once(&t.samples).chain(t.mouths.iter().map(|m| &m.road));
        for line in lines {
            let v: Vec<Volume> = (line.windows(2))
                .map(|w| Volume {
                    a: w[0].p,
                    b: w[1].p,
                    ya: w[0].road_y,
                    yb: w[1].road_y,
                    half: t.width / 2.0,
                    roof: Roof::Sky,
                    class: ocw_world::graph::RoadClass::Path,
                    edge: 0,
                })
                .collect();
            rooms_of(&v, &|v| Room::lane(v, -1.0, 1.0), &mut out);
            rooms_of(&v, &|v| Room::lane(v, -1.5 * EDGE_M, 0.0), &mut slab);
            road.extend(line.iter().map(point));
        }
        Self {
            road,
            over: Cutter::new(&out, 0.0),
            slab: Cutter::new(&slab, 0.0),
        }
    }

    /// Whether a face is the tunnel's own floor: level, at the height of its
    /// road.
    pub fn is_floor(&self, p: [DVec3; 3]) -> bool {
        is_floor(&self.road, p)
    }

    /// Whether a floor carries the carriageway at `p`.
    pub fn is_road(&self, p: DVec3) -> bool {
        self.over.holds(p, 0.05)
    }

    /// Whether `p` lies in the carriageway's own thickness: the closed edge
    /// of its floor where that is cut.
    pub fn is_slab(&self, p: DVec3) -> bool {
        self.slab.holds(p, 0.03)
    }
}

/// The open ways that meet tunnel `edge` at one of its ends, with that end.
pub(crate) fn meet_at_ends(g: &RoadGraph, edge: u32) -> impl Iterator<Item = (u32, [f64; 2])> + '_ {
    let e = &g.edges[edge as usize];
    let ends = [(e.from, e.points[0]), (e.to, e.points[e.points.len() - 1])];
    (g.edges.iter().enumerate())
        .filter(|(_, o)| !o.tunnel)
        .flat_map(move |(i, o)| {
            ends.into_iter()
                .filter(move |(v, _)| o.from == *v || o.to == *v)
                .map(move |(_, p)| (i as u32, p))
        })
}

/// Where a line turns more than 45 degrees.
fn sharp_bends(p: &[[f64; 2]]) -> Vec<[f64; 2]> {
    (p.windows(3))
        .filter(|w| {
            let d = |a: [f64; 2], b: [f64; 2]| [b[0] - a[0], b[1] - a[1]];
            let (u, v) = (d(w[0], w[1]), d(w[1], w[2]));
            let l = u[0].hypot(u[1]) * v[0].hypot(v[1]);
            u[0] * v[0] + u[1] * v[1] < std::f64::consts::FRAC_1_SQRT_2 * l
        })
        .map(|w| w[1])
        .collect()
}

/// Way `i`'s carriageway in pieces, `half` metres to each side.
fn lane_volumes(o: &ocw_world::graph::Edge, i: u32, half: f64) -> Vec<Volume> {
    span_volumes(o, i, half, (0.0, o.length_m()))
}

/// The same from `from` to `to` metres along it.
fn span_volumes(
    o: &ocw_world::graph::Edge,
    i: u32,
    half: f64,
    (from, to): (f64, f64),
) -> Vec<Volume> {
    let pts = tn::span_points(o, from, to);
    (pts.windows(2))
        .map(|w| Volume {
            a: [w[0].1[0], w[0].1[2]],
            b: [w[1].1[0], w[1].1[2]],
            ya: w[0].1[1],
            yb: w[1].1[1],
            half,
            roof: Roof::Sky,
            class: o.class,
            edge: i,
        })
        .collect()
}

/// The rooms beside tunnel `edge`; the ways it goes on as (`next`) and the
/// open ones that meet it at an end are its own road there ([`TURNS_M`]),
/// not another's.
pub fn rooms(pkg: &WorldPackage, g: &RoadGraph, edge: u32, next: [Option<Next>; 2]) -> Rooms {
    let e = &g.edges[edge as usize];
    let ends = [e.points[0], e.points[e.points.len() - 1]];
    let own_road: Vec<(u32, [f64; 2])> = (next.into_iter().zip(ends))
        .filter_map(|(n, end)| Some((n?, end)))
        .flat_map(|(n, end)| n.chain().map(move |x| (x.0, end)))
        .chain(meet_at_ends(g, edge))
        .collect();
    let bounds = |points: &[[f64; 2]], r: f64| {
        points.iter().fold(
            [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ],
            |b, p| {
                [
                    b[0].min(p[0] - r),
                    b[1].min(p[1] - r),
                    b[2].max(p[0] + r),
                    b[3].max(p[1] + r),
                ]
            },
        )
    };
    let meet =
        |a: &[f64; 4], b: &[f64; 4]| a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3];
    // (Its walls and floor go on along the ways in front of its portals.)
    let reach = tn::half_width(e.width_m) + REACH_M;
    let on = (next.into_iter().flatten())
        .flat_map(|n| n.chain())
        .flat_map(|x| g.edges[x.0 as usize].points.windows(2));
    let own: Vec<[f64; 4]> = (e.points.windows(2).chain(on))
        .map(|w| bounds(w, reach))
        .filter(|b| {
            let r = tn::mouth::APPROACH_M + REACH_M;
            meet(b, &bounds(&e.points, r))
        })
        .collect();
    let all = (own.iter()).fold(bounds(&e.points, reach), |a, b| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    });
    let near = |a: [f64; 2], b: [f64; 2], half: f64| {
        let b = bounds(&[a, b], half);
        meet(&all, &b) && own.iter().any(|o| meet(o, &b))
    };
    let (mut tunnels, mut lanes) = (Vec::new(), Vec::new());
    for (i, o) in g.edges.iter().enumerate() {
        if i as u32 == edge || o.profile.is_empty() {
            continue;
        }
        let half = tn::half_width(o.width_m);
        if !(o.points.windows(2)).any(|w| near(w[0], w[1], half)) {
            continue;
        }
        if o.tunnel {
            tunnels.push(i as u32);
        }
        lanes.push(i as u32);
    }
    let close = |v: &Volume| {
        near(v.a, v.b, v.half)
            && !(own_road.iter())
                .any(|(i, p)| *i == v.edge && (v.a[0] - p[0]).hypot(v.a[1] - p[1]) < TURNS_M)
    };
    let mut out = Rooms::default();
    for (i, next) in tn::mouth::goes_on(g, &tunnels) {
        let v: Vec<Volume> = ocw_world::road_clear::tunnel_volumes(pkg, g, i, next)
            .into_iter()
            .filter(|v| v.roof != Roof::Sky && close(v))
            .collect();
        rooms_of(&v, &Room::tube, &mut out.tubes);
    }
    let road = tn::span_points(e, 0.0, e.length_m());
    let road_at = |p: [f64; 2]| {
        let off = |q: &[f64; 3]| (q[0] - p[0]).hypot(q[2] - p[1]);
        (road.iter().map(|x| &x.1))
            .min_by(|a, b| off(a).total_cmp(&off(b)))
            .map_or(f64::INFINITY, |q| q[1])
    };
    for i in lanes {
        let o = &g.edges[i as usize];
        let mut v = lane_volumes(o, i, o.width_m / 2.0 + BESIDE_M);
        // (A way's surface goes on a little past its end.)
        let past = o.width_m / 2.0;
        if let Some(v) = v.first_mut() {
            (v.a, v.ya) = beyond((v.b, v.yb), (v.a, v.ya), past);
        }
        if let Some(v) = v.last_mut() {
            (v.b, v.yb) = beyond((v.a, v.ya), (v.b, v.yb), past);
        }
        v.retain(close);
        let high = ocw_world::passages::headroom_m(o.class) + OVER_M;
        let low = |v: &Volume| match v.ya - road_at(v.a) > CROSSES_M {
            // (The ground over another tunnel is no bank beside it.)
            true if o.tunnel => CROSSED_OVER_M,
            true => CROSSED_OVER_M + bank(pkg, v),
            false => -UNDER_M,
        };
        rooms_of(&v, &|v| Room::lane(v, low(v), high), &mut out.lanes);
    }
    out.squares = squares(pkg, g, &all, &|p| {
        let on = own.iter().any(|b| meet(b, &bounds(&[p], 0.0)));
        let at_end = (ends.iter()).any(|q| (p[0] - q[0]).hypot(p[1] - q[1]) < TURNS_M);
        (on && !at_end).then(|| road_at(p))
    });
    let sharp = sharp_bends(&e.points);
    if !sharp.is_empty() {
        let mut v = lane_volumes(e, edge, e.width_m / 2.0);
        v.retain(|v| {
            (sharp.iter()).any(|p| (v.a[0] - p[0]).hypot(v.a[1] - p[1]) < REACH_M + e.width_m)
        });
        let high = ocw_world::passages::headroom_m(e.class) + OVER_M;
        rooms_of(&v, &|v| Room::lane(v, -UNDER_M, high), &mut out.bends);
    }
    let drawn = (pkg.look.tunnels.as_ref()).map_or_else(Vec::new, |t| t.drawn_spans(e.id.0));
    for (from, to) in drawn {
        let v = span_volumes(e, edge, e.width_m / 2.0, (from, to));
        rooms_of(&v, &|v| Room::lane(v, -UNDER_M, OWN_OVER_M), &mut out.own);
    }
    out
}

/// How high the ground stands over the edges of a way's piece `v` (m): in a
/// world built before the ground was kept off the roads the wall that holds
/// it goes on up to it, a hole was open under it else (Black Forest north,
/// way 199800843).
fn bank(pkg: &WorldPackage, v: &Volume) -> f64 {
    const MOST_M: f64 = 1.0;
    let d = [v.b[0] - v.a[0], v.b[1] - v.a[1]];
    let l = d[0].hypot(d[1]).max(1e-9);
    let n = (l / 1.0).ceil() as usize;
    let (dir, half) = ([d[0] / l, d[1] / l], v.half);
    (0..=n)
        .flat_map(|k| [-1.0, -0.5, 0.5, 1.0].map(|side| (k as f64 / n as f64, side * half)))
        .filter_map(|(t, off)| {
            let q = [
                v.a[0] + d[0] * t - dir[1] * off,
                v.a[1] + d[1] * t + dir[0] * off,
            ];
            Some(pkg.surface_height(q[0], q[1])? - (v.ya + (v.yb - v.ya) * t))
        })
        .fold(0.0, f64::max)
        .min(MOST_M)
}

/// `past` metres on from `to`, coming from `from`, at the same slope.
fn beyond(from: ([f64; 2], f64), to: ([f64; 2], f64), past: f64) -> ([f64; 2], f64) {
    let d = [to.0[0] - from.0[0], to.0[1] - from.0[1]];
    let k = past / d[0].hypot(d[1]).max(1e-3);
    let on = |a: f64, d: f64| a + d * k;
    (
        [on(to.0[0], d[0]), on(to.0[1], d[1])],
        on(to.1, to.1 - from.1),
    )
}

/// The rooms over the squares in the box `all`, where `road_at` gives the
/// height of the tunnel's road beside a point of one.
fn squares(
    pkg: &WorldPackage,
    g: &RoadGraph,
    all: &[f64; 4],
    road_at: &dyn Fn([f64; 2]) -> Option<f64>,
) -> Vec<Slab> {
    /// No square is wider than this (m).
    const WIDE_M: f64 = 400.0;
    let Some(places) = (pkg.junctions.as_ref())
        .and_then(|j| j.index.as_ref())
        .map(|i| &i.places)
    else {
        return Vec::new();
    };
    let near = |lo: [f64; 2], hi: [f64; 2]| {
        lo[0] <= all[2] && hi[0] >= all[0] && lo[1] <= all[3] && hi[1] >= all[1]
    };
    let mut out = Vec::new();
    for i in 0..places.len() {
        let wide = |c: [f64; 2]| near(c.map(|x| x - WIDE_M), c.map(|x| x + WIDE_M));
        if !places.centre(i).is_some_and(wide)
            || !(places.scan(i)).is_some_and(|p| p.solved && near(p.lo, p.hi))
        {
            continue;
        }
        let Some(p) = places.get(i) else {
            continue;
        };
        let Some(surface) = ocw_world::junction::place::PlaceSurface::of(&p) else {
            continue;
        };
        let high = (p.members.iter())
            .filter_map(|m| g.edges.get(m.edge as usize))
            .map(|e| ocw_world::passages::headroom_m(e.class))
            .fold(2.5, f64::max)
            + OVER_M;
        for t in &surface.triangles {
            let t = t.map(|i| DVec3::from(surface.vertices[i as usize]));
            let c = (t[0] + t[1] + t[2]) / 3.0;
            // (A big piece counts by its corners too.)
            let Some(road) = [c, t[0], t[1], t[2]]
                .iter()
                .find_map(|q| road_at([q.x, q.z]))
            else {
                continue;
            };
            let low = match c.y - road > CROSSES_M {
                true => CROSSED_OVER_M,
                false => -UNDER_M,
            };
            out.extend(Slab::new(t, low, high));
        }
    }
    out
}

/// A corner of a piece: where it is, and its weights of the triangle's.
type Corner = (DVec3, DVec3);

/// `poly` cut in two by `plane`: outside of it, and inside.
fn split(poly: &[Corner], plane: Plane) -> (Vec<Corner>, Vec<Corner>) {
    let off: Vec<f64> = (poly.iter()).map(|c| plane.n.dot(c.0) - plane.d).collect();
    let (mut out, mut inside) = (Vec::new(), Vec::new());
    for i in 0..poly.len() {
        let k = (i + 1) % poly.len();
        if off[i] >= 0.0 {
            out.push(poly[i]);
        }
        if off[i] <= 0.0 {
            inside.push(poly[i]);
        }
        if off[i] * off[k] < 0.0 {
            let t = off[i] / (off[i] - off[k]);
            let c = (poly[i].0.lerp(poly[k].0, t), poly[i].1.lerp(poly[k].1, t));
            out.push(c);
            inside.push(c);
        }
    }
    (out, inside)
}

fn area(poly: &[Corner]) -> f64 {
    (1..poly.len().saturating_sub(1))
        .map(|i| {
            (poly[i].0 - poly[0].0)
                .cross(poly[i + 1].0 - poly[0].0)
                .length()
                / 2.0
        })
        .sum()
}

fn thin([a, b, c]: [DVec3; 3]) -> bool {
    let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
    (b - a).cross(c - a).length() < THIN_M * longest
}

type Piece = Vec<Corner>;

/// The rooms ready to cut with.
pub struct Cutter(Vec<([DVec3; 2], Vec<Plane>)>);

impl Cutter {
    /// `less`: this far inside the rooms' walls and roofs only (m).
    pub fn new<'a>(rooms: impl IntoIterator<Item = &'a Room>, less: f64) -> Self {
        Self(
            (rooms.into_iter())
                .map(|r| (r.bounds(), r.planes(less)))
                .collect(),
        )
    }

    /// The roads and squares of `all`.
    pub fn roads_of<'a>(all: impl IntoIterator<Item = &'a Rooms>) -> Self {
        (all.into_iter()).fold(Self(Vec::new()), |c, r| {
            let lanes = r.lanes.iter().map(|r| (r.bounds(), r.planes(0.0)));
            Self(c.0.into_iter().chain(lanes).collect()).and(&r.squares, 0.0)
        })
    }

    fn and(mut self, slabs: &[Slab], less: f64) -> Self {
        (self.0).extend(slabs.iter().map(|q| (q.bounds(), q.planes(less))));
        self
    }

    /// `pieces` of what lies between `lo` and `hi`: what of them is outside
    /// all rooms, and what is in one.
    fn part(&self, pieces: Vec<Piece>, [lo, hi]: [DVec3; 2]) -> (Vec<Piece>, Vec<Piece>) {
        let mut left = pieces;
        let mut within = Vec::new();
        for (b, planes) in &self.0 {
            if lo.cmpgt(b[1]).any() || hi.cmplt(b[0]).any() {
                continue;
            }
            let mut next = Vec::new();
            for poly in left {
                let mut outside = Vec::new();
                let mut rest = poly.clone();
                for p in planes {
                    let (out, inside) = split(&rest, *p);
                    if area(&out) > LEAST_M2 {
                        outside.push(out);
                    }
                    rest = inside;
                    if area(&rest) <= LEAST_M2 {
                        rest.clear();
                        break;
                    }
                }
                if rest.is_empty() {
                    next.push(poly);
                } else {
                    within.push(rest);
                    next.extend(outside);
                }
            }
            left = next;
        }
        (left, within)
    }

    /// What is left of `tri` outside all rooms, but for what lies in the first
    /// of `keep`, and that outside the second: `None` if all of it.
    fn cut(&self, tri: [DVec3; 3], keep: Option<(&Self, &Self)>) -> Option<Vec<Piece>> {
        let bounds = [
            tri[0].min(tri[1]).min(tri[2]),
            tri[0].max(tri[1]).max(tri[2]),
        ];
        let whole = vec![vec![
            (tri[0], DVec3::X),
            (tri[1], DVec3::Y),
            (tri[2], DVec3::Z),
        ]];
        let Some((own, strips)) = keep else {
            let (left, gone) = self.part(whole, bounds);
            return (!gone.is_empty()).then_some(left);
        };
        let (free, mut kept) = own.part(whole, bounds);
        let (left, gone) = self.part(free, bounds);
        kept.extend(left);
        let (left, under) = strips.part(kept, bounds);
        (!gone.is_empty() || !under.is_empty()).then_some(left)
    }

    /// Whether the line from `a` to `b` lies in an upright side of a room.
    fn beside(&self, a: DVec3, b: DVec3) -> bool {
        const E: f64 = 1e-3;
        (self.0.iter()).any(|(_, planes)| {
            (planes.iter())
                .any(|x| x.n.y.abs() < 0.5 && [a, b].iter().all(|p| (x.n.dot(*p) - x.d).abs() < E))
                && [a, b]
                    .iter()
                    .all(|p| planes.iter().all(|x| x.n.dot(*p) <= x.d + E))
        })
    }

    /// Whether `p` lies in one of the rooms or `beside` it at most (m).
    pub fn holds(&self, p: DVec3, beside: f64) -> bool {
        (self.0.iter()).any(|(_, planes)| planes.iter().all(|x| x.n.dot(p) <= x.d + beside))
    }

    /// Cuts the triangles of `m` out of the rooms; of each what lies in
    /// `keep`'s stays.
    pub fn cut_mesh<'k>(&self, m: &mut MeshArrays, keep: &dyn Fn([DVec3; 3]) -> Keep<'k>) {
        if m.indices.is_empty() {
            return;
        }
        let mut indices = Vec::with_capacity(m.indices.len());
        let mut edges: Vec<([u32; 3], [Corner; 2])> = Vec::new();
        for t in std::mem::take(&mut m.indices).as_chunks::<3>().0 {
            let p = t.map(|i| DVec3::from(m.positions[i as usize].map(f64::from)));
            let pieces = match keep(p) {
                Keep::Nothing => self.cut(p, None),
                Keep::Floor { lanes, own, strips } => lanes.cut(p, Some((own, strips))),
            };
            let Some(pieces) = pieces else {
                // (A hair between two rows at one place, too small to be cut,
                // is no wall that may stay in a lane.)
                let mid = (p[0] + p[1] + p[2]) / 3.0;
                if !(thin(p) && self.holds(mid, 0.0)) {
                    indices.extend(t);
                }
                continue;
            };
            if let Keep::Floor { lanes, strips, .. } = keep(p) {
                (pieces.iter())
                    .flat_map(|q| (0..q.len()).map(move |i| [q[i], q[(i + 1) % q.len()]]))
                    .filter(|[a, b]| a.0.distance(b.0) > 5.0 * THIN_M)
                    .filter(|[a, b]| lanes.beside(a.0, b.0) || strips.beside(a.0, b.0))
                    .for_each(|e| edges.push((*t, e)));
            }
            for poly in pieces {
                let base = m.positions.len() as u32;
                for (at, w) in &poly {
                    m.positions.push(at.to_array().map(|v| v as f32));
                    let w = w.to_array().map(|v| v as f32);
                    mixed(&mut m.normals, t, w);
                    mixed(&mut m.colors, t, w);
                    mixed(&mut m.uvs, t, w);
                    mixed(&mut m.uvs_b, t, w);
                }
                for i in 1..poly.len() - 1 {
                    if !thin([poly[0].0, poly[i].0, poly[i + 1].0]) {
                        let i = i as u32;
                        indices.extend([base, base + i, base + i + 1]);
                    }
                }
            }
        }
        // The edge of a cut floor: open, a line of sky showed under it.
        for (t, [a, b]) in edges {
            let base = m.positions.len() as u32;
            let down = DVec3::Y * EDGE_M;
            for (at, w) in [(a.0, a.1), (b.0, b.1), (b.0 - down, b.1), (a.0 - down, a.1)] {
                m.positions.push(at.to_array().map(|v| v as f32));
                let w = w.to_array().map(|v| v as f32);
                mixed(&mut m.normals, &t, w);
                mixed(&mut m.colors, &t, w);
                mixed(&mut m.uvs, &t, w);
                mixed(&mut m.uvs_b, &t, w);
            }
            indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
            indices.extend([base, base + 2, base + 1, base, base + 3, base + 2]);
        }
        m.indices = indices;
    }
}

/// What of a triangle stays in the rooms.
pub enum Keep<'a> {
    Nothing,
    /// The tunnel's floor: cut out of the other ways' lanes only, and not
    /// where it carries the tunnel's own carriageway (two carriageways over
    /// each other are the heights' fault, 4.8.6 Q2); and it ends where the
    /// strip of an open stretch does, whose last row may lie at an angle to
    /// the lining's in a bend.
    Floor {
        lanes: &'a Cutter,
        own: &'a Cutter,
        strips: &'a Cutter,
    },
}

/// Appends the mean of a triangle's three values by their weights (nothing
/// to an attribute the mesh does not have).
fn mixed<const N: usize>(v: &mut Vec<[f32; N]>, t: &[u32; 3], w: [f32; 3]) {
    if v.is_empty() {
        return;
    }
    let of = t.map(|i| v[i as usize]);
    v.push(std::array::from_fn(|j| {
        (0..3).map(|k| of[k][j] * w[k]).sum()
    }));
}

/// Whether a face is the tunnel's own floor: level, at the height of its
/// road (`road`: points of its middle, x, height, z).
fn is_floor(road: &[DVec3], p: [DVec3; 3]) -> bool {
    let n = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
    if n.y.abs() < 0.9 {
        return false;
    }
    let mid = (p[0] + p[1] + p[2]) / 3.0;
    let off = |q: &DVec3| (q.x - mid.x).powi(2) + (q.z - mid.z).powi(2);
    (road.iter())
        .min_by(|a, b| off(a).total_cmp(&off(b)))
        .is_some_and(|q| (q.y - mid.y).abs() < FLOOR_M + 0.15 * off(q).sqrt().min(2.0))
}

#[cfg(test)]
mod tests;
