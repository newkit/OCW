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

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use bevy::math::DVec3;
use ocw_world::graph::RoadGraph;
use ocw_world::package::WorldPackage;
use ocw_world::tunnels as tn;
use ocw_world::tunnels::hall::{self, Hall};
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
pub(crate) const TURNS_M: f64 = 15.0;
/// A way this far over the tunnel's road crosses over it (m) …
const CROSSES_M: f64 = 2.2;
/// … and its room begins this far over it (m): the walls before a portal
/// hold the ground beside that way and end a hand over it.
const CROSSED_OVER_M: f64 = 0.12;
/// A tunnel's floor this little over its own strip ends there (m).
const OWN_OVER_M: f64 = 0.2;
/// Nothing stands closer to another way's carriageway than this (m).
const BESIDE_M: f64 = 0.15;
/// The lid of a tunnel under a road that cuts into its roof lies this far
/// under that road (m); it is only looked for this far over the tunnel's own.
const UNDER_WAY_M: f64 = 0.06;
const LIDS_FROM_M: f64 = 2.0;
/// The most headroom a way has (m).
const HEADROOM_M: f64 = 4.5 + OVER_M;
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

    /// Its lower side and its two upright ones, a hair out.
    fn under_and_sides(&self) -> [[DVec3; 4]; 3] {
        let at = |s: f64, [l, h]: [f64; 2]| {
            DVec3::new(
                self.a[0] + self.dir[0] * s - self.dir[1] * l,
                self.y + self.slope * s + h,
                self.a[1] + self.dir[1] * s + self.dir[0] * l,
            )
        };
        let wide = |l: f64| l + l.signum() * 2.0 * THIN_M;
        let o = |i: usize| [wide(self.outline[i][0]), self.outline[i][1]];
        [(0, 1), (1, 2), (3, 0)].map(|(i, k)| {
            [
                at(0.0, o(i)),
                at(self.len, o(i)),
                at(self.len, o(k)),
                at(0.0, o(k)),
            ]
        })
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

    /// As [`Room::under_and_sides`].
    fn under_and_sides(&self) -> Vec<Vec<DVec3>> {
        let up = |p: DVec3, h: f64| p + DVec3::Y * h;
        let [a, b, c] = self.p;
        let side = |[p, q]: [DVec3; 2]| {
            let off = (q - p).cross(DVec3::Y).normalize_or_zero() * 2.0 * THIN_M;
            let (p, q) = (p + off, q + off);
            vec![
                up(p, self.low),
                up(q, self.low),
                up(q, self.high),
                up(p, self.high),
            ]
        };
        let under = [a, b, c].map(|p| up(p, self.low)).to_vec();
        [[a, b], [b, c], [c, a]]
            .into_iter()
            .map(side)
            .chain([under])
            .collect()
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

/// The opening in front of a portal: the room over the road that goes on
/// there (`road`: points and heights), `width` metres wide, up to the
/// headroom of a `class`.
pub fn opening(
    road: &[([f64; 2], f64)],
    width: f64,
    class: ocw_world::graph::RoadClass,
) -> Vec<Room> {
    let v: Vec<Volume> = (road.windows(2))
        .map(|w| Volume {
            a: w[0].0,
            b: w[1].0,
            ya: w[0].1,
            yb: w[1].1,
            half: width / 2.0 + BESIDE_M,
            roof: Roof::Sky,
            class,
            edge: 0,
        })
        .collect();
    let high = ocw_world::passages::headroom_m(class) + OVER_M;
    let mut out = Vec::new();
    rooms_of(&v, &|v| Room::lane(v, -UNDER_M, high), &mut out);
    out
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
    /// The roads that cross over it (in [`Self::lanes`] too), from
    /// [`UNDER_WAY_M`] under their surface: where one cuts its roof or the
    /// top of its walls away, [`Self::lids`] close it.
    pub over: Vec<Room>,
    /// The squares and junctions that cross over it, the same.
    pub over_squares: Vec<Slab>,
    /// The rooms of the squares under the hill beside it, those at its own
    /// ends too: nothing but its floor stands in them.
    pub halls: Vec<Slab>,
    /// The halls it draws: each is drawn by the first tunnel there.
    pub caves: Vec<Cave>,
}

/// The rooms over the corners of a square under a hill
/// ([`ocw_world::tunnels::hall`]) and the insides of the tunnels that open
/// into them.
#[derive(Debug, Clone, PartialEq)]
pub struct Cave {
    floor: Vec<[DVec3; 3]>,
    walls: Vec<[DVec3; 2]>,
    tubes: Vec<Room>,
}

/// The walls of a hall stand this far outside its room, or they would be cut
/// with what stands in it (m).
const WALL_OUT_M: f64 = 2.0 * SHRINK_M;
/// The floor beside a square lies this far under its surface (m).
const BESIDE_UNDER_M: f64 = 0.04;

impl Cave {
    fn of(h: &Hall, tubes: Vec<Room>) -> Self {
        let round = |r: &Vec<[f64; 3]>| -> Vec<[DVec3; 2]> {
            (0..r.len())
                .map(|i| [r[i].into(), r[(i + 1) % r.len()].into()])
                .collect()
        };
        Self {
            floor: h.rooms().map(|t| t.map(DVec3::from)).collect(),
            walls: h.corners.iter().flat_map(round).collect(),
            tubes,
        }
    }

    fn framed(mut self, f: &ocw_world::world_set::Frame) -> Self {
        let points = (self.floor.iter_mut().flatten()).chain(self.walls.iter_mut().flatten());
        for q in points {
            let [x, z] = f.apply([q.x, q.z]);
            (q.x, q.z) = (x, z);
        }
        self.tubes = self.tubes.into_iter().map(|r| r.framed(f)).collect();
        self
    }

    /// Its walls, its roof and the floor beside its square, cut out of the
    /// tunnels that open into it; the walls out of `halls` too (where the
    /// rooms over two corners meet).
    pub fn mesh(&self, halls: &[Slab]) -> MeshArrays {
        let mut m = MeshArrays::default();
        for [a, b] in &self.walls {
            let out = (*b - *a).cross(DVec3::Y).normalize_or_zero() * WALL_OUT_M;
            crate::tunnel_mesh::hall_wall(&mut m, [*a + out, *b + out], hall::ROOF_M);
        }
        Cutter::default()
            .and(halls, 0.0)
            .cut_mesh(&mut m, None, &|_| Keep::Nothing);
        let (low, high) = (DVec3::Y * BESIDE_UNDER_M, DVec3::Y * hall::ROOF_M);
        for t in &self.floor {
            crate::tunnel_mesh::hall_level(&mut m, t.map(|p| p + high), true);
            crate::tunnel_mesh::hall_level(&mut m, t.map(|p| p - low), false);
        }
        Cutter::new(&self.tubes, 0.0).cut_mesh(&mut m, None, &|_| Keep::Nothing);
        m
    }
}

impl Rooms {
    pub fn is_empty(&self) -> bool {
        self.tubes.is_empty()
            && self.lanes.is_empty()
            && self.squares.is_empty()
            && self.own.is_empty()
            && self.bends.is_empty()
            && self.halls.is_empty()
            && self.caves.is_empty()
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
            over: all(self.over),
            over_squares: (self.over_squares.into_iter())
                .map(|q| q.framed(f))
                .collect(),
            halls: (self.halls.into_iter()).map(|q| q.framed(f)).collect(),
            caves: (self.caves.into_iter()).map(|c| c.framed(f)).collect(),
        }
    }

    /// What closes a tunnel (`samples`, `sections`) under the roads that cross
    /// it so low that they cut into its roof: the underside of the road, and
    /// the faces of what is left of the roof beside it. The roof is a flat
    /// slab or the vault, as thick as the lining. Without them the sun and
    /// the houses behind showed under the road (Andorra, way 308706383).
    pub fn lids(&self, samples: &[tn::AxisSample], sections: &[tn::Section]) -> Vec<Vec<DVec3>> {
        let mut out = Vec::new();
        for w in samples.windows(2) {
            let mid = (w[0].s + w[1].s) / 2.0;
            let of = |k: &&tn::Section| (k.from..=k.to).contains(&mid);
            let Some(kind) = sections.iter().find(of).map(|k| k.kind) else {
                continue;
            };
            let h = w[0].half.max(w[1].half) + tn::LINING_M;
            let flat = |top: f64| vec![[-h, LIDS_FROM_M], [h, LIDS_FROM_M], [h, top], [-h, top]];
            let outline = match kind {
                tn::SectionKind::Open => continue,
                tn::SectionKind::Gallery { .. } => flat(tn::GALLERY_ROOF_M + tn::GALLERY_SLAB_M),
                tn::SectionKind::Box => flat(tn::BOX_ROOF_M + tn::BOX_SLAB_M),
                tn::SectionKind::Bored => {
                    let mut o = vec![[-h, LIDS_FROM_M], [h, LIDS_FROM_M]];
                    o.extend((0..=14).map(|k| {
                        let a = std::f64::consts::PI * f64::from(k) / 14.0;
                        let up = (tn::CROWN_M + tn::LINING_M - tn::WALL_M) * a.sin();
                        [h * a.cos(), tn::WALL_M + up]
                    }));
                    o
                }
            };
            let v = Volume {
                a: w[0].p,
                b: w[1].p,
                ya: w[0].road_y,
                yb: w[1].road_y,
                half: h,
                roof: Roof::Sky,
                class: ocw_world::graph::RoadClass::Path,
                edge: 0,
            };
            let Some(shell) = Room::new(&v, outline) else {
                continue;
            };
            let ([lo, hi], planes) = (shell.bounds(), shell.planes(0.0));
            let near = |b: [DVec3; 2]| !lo.cmpgt(b[1]).any() && !hi.cmplt(b[0]).any();
            let ways = (self.over.iter().filter(|r| near(r.bounds())))
                .flat_map(|r| r.under_and_sides().map(|f| f.to_vec()));
            let squares = (self.over_squares.iter().filter(|q| near(q.bounds())))
                .flat_map(Slab::under_and_sides);
            for face in ways.chain(squares) {
                let mut poly: Piece = face.iter().map(|p| (*p, DVec3::ZERO)).collect();
                for p in &planes {
                    poly = split(&poly, *p).1;
                }
                if poly.len() > 2 && area(&poly) > LEAST_M2 {
                    out.push(poly.into_iter().map(|c| c.0).collect());
                }
            }
        }
        out
    }

    /// To cut walls with: all of them, `less` metres inside.
    pub fn cutter(&self, less: f64) -> Cutter {
        let all = self.tubes.iter().chain(&self.lanes).chain(&self.bends);
        Cutter::new(all, less)
            .and(&self.squares, less)
            .and(&self.halls, less)
    }

    /// The same of the other tunnels' insides alone.
    pub fn insides(&self) -> Cutter {
        Cutter::new(&self.tubes, 0.0)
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
    /// Its clear profile.
    pub clear: Cutter,
    /// The carriageway itself with its closed edge ([`EDGE_M`]).
    slab: Cutter,
}

impl OwnRoad {
    pub fn of(t: &crate::tunnel::PackageTunnel) -> Self {
        let point = |x: &tn::AxisSample| DVec3::new(x.p[0], x.road_y, x.p[1]);
        let (mut out, mut slab, mut clear) = (Vec::new(), Vec::new(), Vec::new());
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
            rooms_of(&v, &|v| Room::lane(v, -1.0, HEADROOM_M), &mut clear);
            rooms_of(&v, &|v| Room::lane(v, -1.5 * EDGE_M, 0.0), &mut slab);
            road.extend(line.iter().map(point));
        }
        Self {
            road,
            over: Cutter::new(&out, 0.0),
            clear: Cutter::new(&clear, 0.0),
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

/// The open ones of `ways` that meet tunnel `edge` at one of its ends, with
/// that end.
pub(crate) fn meet_at_ends<'g>(
    g: &'g RoadGraph,
    edge: u32,
    ways: impl Iterator<Item = u32> + 'g,
) -> impl Iterator<Item = (u32, [f64; 2])> + 'g {
    let e = &g.edges[edge as usize];
    let ends = [(e.from, e.points[0]), (e.to, e.points[e.points.len() - 1])];
    (ways.map(|i| (i, &g.edges[i as usize])))
        .filter(|(_, o)| !o.tunnel)
        .flat_map(move |(i, o)| {
            ends.into_iter()
                .filter(move |(v, _)| o.from == *v || o.to == *v)
                .map(move |(_, p)| (i, p))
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

/// A box on the map: the least x and z, the greatest.
type Area = [f64; 4];

fn area_of(points: &[[f64; 2]], r: f64) -> Area {
    let none = f64::INFINITY;
    points.iter().fold([none, none, -none, -none], |b, p| {
        [
            b[0].min(p[0] - r),
            b[1].min(p[1] - r),
            b[2].max(p[0] + r),
            b[3].max(p[1] + r),
        ]
    })
}

fn both(a: Area, b: Area) -> Area {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn meet(a: &Area, b: &Area) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// The cells of `size` metres that a box from `lo` to `hi` meets.
fn cells(lo: [f64; 2], hi: [f64; 2], size: f64) -> impl Iterator<Item = (i32, i32)> {
    let at = |v: f64| (v / size).floor() as i32;
    let z = at(lo[1])..=at(hi[1]);
    (at(lo[0])..=at(hi[0])).flat_map(move |x| z.clone().map(move |z| (x, z)))
}

/// Where a tunnel's rooms are looked for: beside its own line, and beside the
/// ways in front of its portals, along which its walls and floor go on.
fn round_of(g: &RoadGraph, edge: u32, next: [Option<Next>; 2]) -> Vec<Area> {
    let e = &g.edges[edge as usize];
    let reach = tn::half_width(e.width_m) + REACH_M;
    let near = area_of(&e.points, tn::mouth::APPROACH_M + REACH_M);
    let on = (next.into_iter().flatten())
        .flat_map(|n| n.chain())
        .flat_map(|x| g.edges[x.0 as usize].points.windows(2));
    (e.points.windows(2).chain(on))
        .map(|w| area_of(w, reach))
        .filter(|b| meet(b, &near))
        .collect()
}

/// A square's surface in pieces, each with its room's height.
type Square = Rc<(Vec<[DVec3; 3]>, f64)>;
type Edges = BTreeMap<u32, [Option<Next>; 2]>;

/// The ways and squares beside some tunnels, looked up once for all of them:
/// each tunnel for itself went through all the roads of the world (Tenerife,
/// 394 tunnels: 10 s).
pub struct Nearby<'a> {
    pkg: &'a WorldPackage,
    g: &'a RoadGraph,
    /// By cell of [`Self::CELL_M`].
    ways: HashMap<(i32, i32), Vec<u32>>,
    places: HashMap<(i32, i32), Vec<u32>>,
    /// How the tunnels among them go on.
    next: Edges,
    volumes: RefCell<HashMap<u32, Rc<Vec<Volume>>>>,
    squares: RefCell<HashMap<u32, Option<Square>>>,
    /// The squares under the hill, with the box round each.
    halls: Vec<(Hall, Area)>,
}

impl<'a> Nearby<'a> {
    const CELL_M: f64 = 32.0;

    /// What lies beside `tunnels`, each with how it goes on.
    pub fn new(pkg: &'a WorldPackage, g: &'a RoadGraph, tunnels: &Edges) -> Self {
        let mut wanted: HashSet<(i32, i32)> = HashSet::new();
        let mut all = area_of(&[], 0.0);
        for (&i, &next) in tunnels {
            for b in round_of(g, i, next) {
                wanted.extend(cells([b[0], b[1]], [b[2], b[3]], Self::CELL_M));
                all = both(all, b);
            }
        }
        let mut ways: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        let mut inside = Vec::new();
        for (i, e) in g.edges.iter().enumerate().filter(|_| !wanted.is_empty()) {
            if e.profile.is_empty() {
                continue;
            }
            let half = tn::half_width(e.width_m);
            let mut here = false;
            for w in e.points.windows(2) {
                let b = area_of(w, half);
                if !meet(&all, &b) {
                    continue;
                }
                for c in cells([b[0], b[1]], [b[2], b[3]], Self::CELL_M) {
                    if wanted.contains(&c) {
                        let of = ways.entry(c).or_default();
                        if of.last() != Some(&(i as u32)) {
                            of.push(i as u32);
                        }
                        here = true;
                    }
                }
            }
            if here && e.tunnel {
                inside.push(i as u32);
            }
        }
        /// No square is wider than this (m).
        const WIDE_M: f64 = 400.0;
        let mut places: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        if let Some(index) = pkg.junctions.as_ref().and_then(|j| j.index.as_ref()) {
            let of = &index.places;
            for i in 0..of.len() {
                if !(of.centre(i)).is_some_and(|c| meet(&all, &area_of(&[c], WIDE_M))) {
                    continue;
                }
                let Some(p) = of.scan(i).filter(|p| p.solved) else {
                    continue;
                };
                if !meet(&all, &[p.lo[0], p.lo[1], p.hi[0], p.hi[1]]) {
                    continue;
                }
                for c in cells(p.lo, p.hi, Self::CELL_M) {
                    if wanted.contains(&c) {
                        places.entry(c).or_default().push(i as u32);
                    }
                }
            }
        }
        let halls = match wanted.is_empty() {
            true => Vec::new(),
            false => ocw_world::road_clear::halls(pkg, [all[0], all[1]], [all[2], all[3]]),
        };
        let boxed = |h: Hall| {
            let [lo, hi] = h.bounds();
            (h, [lo[0], lo[1], hi[0], hi[1]])
        };
        Self {
            halls: halls.into_iter().map(boxed).collect(),
            pkg,
            g,
            ways,
            places,
            next: tn::mouth::goes_on(g, &inside),
            volumes: RefCell::default(),
            squares: RefCell::default(),
        }
    }

    /// Those of `of` in the cells of `own`, in their order.
    fn within(of: &HashMap<(i32, i32), Vec<u32>>, own: &[Area]) -> Vec<u32> {
        let mut out: Vec<u32> = (own.iter())
            .flat_map(|b| cells([b[0], b[1]], [b[2], b[3]], Self::CELL_M))
            .filter_map(|c| of.get(&c))
            .flatten()
            .copied()
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The inside of tunnel `i`.
    fn volumes(&self, i: u32) -> Rc<Vec<Volume>> {
        let mut all = self.volumes.borrow_mut();
        let of = || {
            let next = self.next.get(&i).copied().unwrap_or_default();
            ocw_world::road_clear::tunnel_volumes(self.pkg, self.g, i, next).into()
        };
        all.entry(i).or_insert_with(of).clone()
    }

    /// The surface of square `i` with the headroom over it.
    fn square(&self, i: u32) -> Option<Square> {
        let of = || {
            let index = self.pkg.junctions.as_ref()?.index.as_ref()?;
            let p = index.places.get(i as usize)?;
            let surface = ocw_world::junction::place::PlaceSurface::of(&p)?;
            let high = (p.members.iter())
                .filter_map(|m| self.g.edges.get(m.edge as usize))
                .map(|e| ocw_world::passages::headroom_m(e.class))
                .fold(2.5, f64::max)
                + OVER_M;
            let tris = (surface.triangles.iter())
                .map(|t| t.map(|i| DVec3::from(surface.vertices[i as usize])))
                .collect();
            Some(Rc::new((tris, high)))
        };
        (self.squares.borrow_mut().entry(i))
            .or_insert_with(of)
            .clone()
    }
}

/// The rooms beside tunnel `edge`; the ways it goes on as (`next`) and the
/// open ones that meet it at an end are its own road there ([`TURNS_M`]),
/// not another's.
pub fn rooms(of: &Nearby<'_>, edge: u32, next: [Option<Next>; 2]) -> Rooms {
    let (pkg, g) = (of.pkg, of.g);
    let e = &g.edges[edge as usize];
    let ends = [e.points[0], e.points[e.points.len() - 1]];
    let own = round_of(g, edge, next);
    let ways = Nearby::within(&of.ways, &own);
    let own_road: Vec<(u32, [f64; 2])> = (next.into_iter().zip(ends))
        .filter_map(|(n, end)| Some((n?, end)))
        .flat_map(|(n, end)| n.chain().map(move |x| (x.0, end)))
        .chain(meet_at_ends(g, edge, ways.iter().copied()))
        .collect();
    let all = (own.iter()).fold(area_of(&[], 0.0), |a, b| both(a, *b));
    let near = |a: [f64; 2], b: [f64; 2], half: f64| {
        let b = area_of(&[a, b], half);
        meet(&all, &b) && own.iter().any(|o| meet(o, &b))
    };
    let (mut tunnels, mut lanes) = (Vec::new(), Vec::new());
    for i in ways.into_iter().filter(|i| *i != edge) {
        let o = &g.edges[i as usize];
        let half = tn::half_width(o.width_m);
        if !(o.points.windows(2)).any(|w| near(w[0], w[1], half)) {
            continue;
        }
        if o.tunnel {
            tunnels.push(i);
        }
        lanes.push(i);
    }
    let close = |v: &Volume| {
        near(v.a, v.b, v.half)
            && !(own_road.iter())
                .any(|(i, p)| *i == v.edge && (v.a[0] - p[0]).hypot(v.a[1] - p[1]) < TURNS_M)
    };
    let mut out = Rooms::default();
    for i in tunnels {
        let v: Vec<Volume> = (of.volumes(i).iter().copied())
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
        let over = |v: &Volume| v.ya - road_at(v.a) > CROSSES_M && !o.tunnel;
        let lid = |v: &Volume| over(v).then(|| Room::lane(v, -UNDER_WAY_M, high))?;
        rooms_of(&v, &lid, &mut out.over);
        // Under the carriageway itself the roof ends below its surface: up to
        // that hand over it a tube's crown lay across the road.
        let half = o.width_m / 2.0;
        let deck =
            |v: &Volume| over(v).then(|| Room::lane(&Volume { half, ..*v }, -UNDER_WAY_M, high))?;
        rooms_of(&v, &deck, &mut out.lanes);
    }
    [out.squares, out.over_squares] = squares(of, &own, &|p| {
        let on = own.iter().any(|b| meet(b, &area_of(&[p], 0.0)));
        let at_end = (ends.iter()).any(|q| (p[0] - q[0]).hypot(p[1] - q[1]) < TURNS_M);
        (on && !at_end).then(|| road_at(p))
    });
    for (h, b) in of
        .halls
        .iter()
        .filter(|(_, b)| own.iter().any(|o| meet(o, b)))
    {
        let slab = |t: [[f64; 3]; 3], high| Slab::new(t.map(DVec3::from), -UNDER_M, high);
        (out.halls).extend(h.rooms().filter_map(|t| slab(t, hall::ROOF_M)));
        (out.halls).extend(h.floor.iter().filter_map(|t| slab(*t, HEADROOM_M)));
        if h.ways.first() != Some(&edge) || h.corners.is_empty() {
            continue;
        }
        // (All that lie there: one may pass by.)
        let mut tubes = Vec::new();
        for i in Nearby::within(&of.ways, &[*b]) {
            if !g.edges[i as usize].tunnel {
                continue;
            }
            let here = |v: &Volume| v.roof != Roof::Sky && meet(b, &area_of(&[v.a, v.b], v.half));
            let v: Vec<Volume> = of.volumes(i).iter().copied().filter(here).collect();
            rooms_of(&v, &Room::tube, &mut tubes);
        }
        out.caves.push(Cave::of(h, tubes));
    }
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

/// The rooms over the squares in the boxes `own`, where `road_at` gives the
/// height of the tunnel's road beside a point of one.
/// Also those over the tunnel as [`Rooms::over_squares`].
fn squares(
    of: &Nearby<'_>,
    own: &[Area],
    road_at: &dyn Fn([f64; 2]) -> Option<f64>,
) -> [Vec<Slab>; 2] {
    let (mut out, mut over) = (Vec::new(), Vec::new());
    for i in Nearby::within(&of.places, own) {
        let Some(square) = of.square(i) else {
            continue;
        };
        let (tris, high) = &*square;
        for &t in tris {
            let c = (t[0] + t[1] + t[2]) / 3.0;
            // (A big piece counts by its corners too.)
            let Some(road) = [c, t[0], t[1], t[2]]
                .iter()
                .find_map(|q| road_at([q.x, q.z]))
            else {
                continue;
            };
            let low = match c.y - road > CROSSES_M {
                // (The surface itself: no wall beside it is meant.)
                true => {
                    over.extend(Slab::new(t, -UNDER_WAY_M, *high));
                    -UNDER_WAY_M
                }
                false => -UNDER_M,
            };
            out.extend(Slab::new(t, low, *high));
        }
    }
    [out, over]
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

fn bounds([a, b, c]: [DVec3; 3]) -> [DVec3; 2] {
    [a.min(b).min(c), a.max(b).max(c)]
}

fn thin([a, b, c]: [DVec3; 3]) -> bool {
    let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
    (b - a).cross(c - a).length() < THIN_M * longest
}

type Piece = Vec<Corner>;

/// A room ready to cut with: where it lies, and its sides.
type Ready = ([DVec3; 2], Vec<Plane>);

/// The rooms ready to cut with.
#[derive(Default)]
pub struct Cutter {
    rooms: Vec<Ready>,
    /// Those over each cell of [`Self::CELL_M`].
    cells: HashMap<(i32, i32), Vec<u32>>,
}

impl Cutter {
    const CELL_M: f64 = 8.0;

    /// `less`: this far inside the rooms' walls and roofs only (m).
    pub fn new<'a>(rooms: impl IntoIterator<Item = &'a Room>, less: f64) -> Self {
        Self::of(
            (rooms.into_iter())
                .map(|r| (r.bounds(), r.planes(less)))
                .collect(),
        )
    }

    fn of(rooms: Vec<Ready>) -> Self {
        let mut at: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (i, ([lo, hi], _)) in rooms.iter().enumerate() {
            for c in cells([lo.x, lo.z], [hi.x, hi.z], Self::CELL_M) {
                at.entry(c).or_default().push(i as u32);
            }
        }
        Self { rooms, cells: at }
    }

    /// The roads and squares of `all`.
    pub fn roads_of<'a>(all: impl IntoIterator<Item = &'a Rooms>) -> Self {
        let of = |r: &Rooms| -> Vec<Ready> {
            let lanes = r.lanes.iter().map(|r| (r.bounds(), r.planes(0.0)));
            let squares = r.squares.iter().map(|q| (q.bounds(), q.planes(0.0)));
            lanes.chain(squares).collect()
        };
        Self::of(all.into_iter().flat_map(of).collect())
    }

    fn and(mut self, slabs: &[Slab], less: f64) -> Self {
        (self.rooms).extend(slabs.iter().map(|q| (q.bounds(), q.planes(less))));
        Self::of(self.rooms)
    }

    /// The rooms that may reach into what lies between `lo` and `hi`, in
    /// their order.
    fn near(&self, lo: DVec3, hi: DVec3) -> Vec<&Ready> {
        if self.rooms.is_empty() {
            return Vec::new();
        }
        let mut at: Vec<u32> = cells([lo.x, lo.z], [hi.x, hi.z], Self::CELL_M)
            .filter_map(|c| self.cells.get(&c))
            .flatten()
            .copied()
            .collect();
        at.sort_unstable();
        at.dedup();
        (at.into_iter().map(|i| &self.rooms[i as usize]))
            .filter(|(b, _)| !lo.cmpgt(b[1]).any() && !hi.cmplt(b[0]).any())
            .collect()
    }

    /// `pieces` of what lies between `lo` and `hi`: what of them is outside
    /// all rooms, and what is in one.
    fn part(&self, pieces: Vec<Piece>, [lo, hi]: [DVec3; 2]) -> (Vec<Piece>, Vec<Piece>) {
        let mut left = pieces;
        let mut within = Vec::new();
        for (_, planes) in self.near(lo, hi) {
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
        let bounds = bounds(tri);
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

    /// Whether the line from `a` to `b` lies in a side of a room that leans
    /// less than `lean` (its normal's height).
    fn beside(&self, a: DVec3, b: DVec3, lean: f64) -> bool {
        const E: f64 = 1e-3;
        let near = self.near(a.min(b) - DVec3::splat(E), a.max(b) + DVec3::splat(E));
        near.iter().any(|(_, planes)| {
            (planes.iter())
                .any(|x| x.n.y.abs() < lean && [a, b].iter().all(|p| (x.n.dot(*p) - x.d).abs() < E))
                && [a, b]
                    .iter()
                    .all(|p| planes.iter().all(|x| x.n.dot(*p) <= x.d + E))
        })
    }

    /// The edges of `m`, cut out of the rooms, where it ends at one.
    pub fn ends(&self, m: &MeshArrays) -> Vec<[DVec3; 2]> {
        let mut out = Vec::new();
        for t in m.indices.as_chunks::<3>().0 {
            let p = t.map(|i| DVec3::from(m.positions[i as usize].map(f64::from)));
            let [lo, hi] = bounds(p);
            let e = DVec3::splat(0.01);
            if self.near(lo - e, hi + e).is_empty() {
                continue;
            }
            let edges = [[p[0], p[1]], [p[1], p[2]], [p[2], p[0]]];
            out.extend(edges.into_iter().filter(|[a, b]| self.beside(*a, *b, 2.0)));
        }
        out
    }

    /// Whether `p` lies in one of the rooms or `beside` it at most (m).
    pub fn holds(&self, p: DVec3, beside: f64) -> bool {
        let r = DVec3::splat(2.0 * beside);
        (self.near(p - r, p + r).iter())
            .any(|(_, planes)| planes.iter().all(|x| x.n.dot(p) <= x.d + beside))
    }

    /// Cuts the triangles of `m` out of the rooms and of `strips`, its floor's
    /// alone ([`Keep::Floor`]); of each what lies in `keep`'s stays.
    pub fn cut_mesh<'k>(
        &self,
        m: &mut MeshArrays,
        strips: Option<&Self>,
        keep: &dyn Fn([DVec3; 3]) -> Keep<'k>,
    ) {
        if m.indices.is_empty() {
            return;
        }
        let mut indices = Vec::with_capacity(m.indices.len());
        let mut edges: Vec<([u32; 3], [Corner; 2])> = Vec::new();
        for t in std::mem::take(&mut m.indices).as_chunks::<3>().0 {
            let p = t.map(|i| DVec3::from(m.positions[i as usize].map(f64::from)));
            let [lo, hi] = bounds(p);
            let beside = |c: &Self| c.near(lo, hi).is_empty();
            if beside(self) && strips.is_none_or(beside) {
                indices.extend(t);
                continue;
            }
            let keep = keep(p);
            let pieces = match &keep {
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
            if let Keep::Floor { lanes, strips, .. } = &keep {
                (pieces.iter())
                    .flat_map(|q| (0..q.len()).map(move |i| [q[i], q[(i + 1) % q.len()]]))
                    .filter(|[a, b]| a.0.distance(b.0) > 5.0 * THIN_M)
                    .filter(|[a, b]| lanes.beside(a.0, b.0, 0.5) || strips.beside(a.0, b.0, 0.5))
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
