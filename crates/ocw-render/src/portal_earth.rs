//! The hill closes behind a tunnel's portal (spec 4.8.6 *The hill closes
//! behind a portal*). The terrain is a 5 m grid: one of its cells behind a
//! portal's frame lies partly under the road in front of it, and the rule
//! that no ground stands on a road pulls the whole cell down – the tube
//! then lies on the slope as a bare concrete pipe (the Steg tunnel's upper
//! end, Liechtenstein). The road stays free, and the hill is made up here:
//! earth over the tube from the frame's back into the slope, falling off to
//! the sides at 1:1.5 like a cut-and-cover tunnel's, in 1 m steps instead
//! of 5 m ones, ended beside every other road and building, with a low
//! concrete wall to the front beside the frame.
//!
//! Everywhere it ends on the ground. Where the hill falls as steeply the
//! earth falls steeper, up to [`RUNS`]; where it would not meet the ground
//! even so it covers the tube only as high as it does, and at a cliff not at
//! all: the tube stays bare there ([`Side`]). Drawn on regardless it ended in
//! the air (Tenerife, 2026-12-28: a concrete wall tens of metres high beside
//! a small path tunnel). [`rims`] looks for such an end.
//!
//! [`earth`] makes it from the package as it is; both apps draw it with the
//! terrain's own material ([`crate::tunnel`]), the road rules count it as
//! terrain ([`crate::road_rules`]), and [`bare_m2`] measures how much of the
//! tubes still lies in the open.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use bevy::prelude::*;
use ocw_world::graph::RoadGraph;
use ocw_world::junction::place::PlaceSurface;
use ocw_world::package::{TileKey, WorldPackage};
use ocw_world::tunnels as tn;
use ocw_world::tunnels::SectionKind;
use ocw_world::tunnels::mouth::{Mouth, roofed};

use crate::junction_mesh::PackageJunctions;
use crate::package::MeshArrays;
use crate::tunnel::PackageTunnel;

/// The earth lies this deep over the tube's inside (m): under the top of the
/// portal's frame (0.9 m).
const DEPTH_M: f64 = 0.65;
/// It falls off to the sides by one metre over this many: over the first
/// with which it meets the ground.
const RUNS: [f64; 5] = [1.5, 1.2, 1.0, 0.8, 0.65];
const STEEPEST: f64 = RUNS[RUNS.len() - 1];
/// It lies so far over the ground at most where that is this much lower than
/// the tunnel's road (m): the most its wall to the front is high under the
/// roof.
const DEEP_M: f64 = 2.5;
/// It meets the ground no deeper than this under the tunnel's road (m):
/// down a cliff it was a ribbon of wall and earth 40 m long (Tenerife way
/// 1154534472).
const FOOT_M: f64 = 5.0;
/// Beside the tube it is this much higher than over its roof's edge, and
/// falls from this far beside it (m): the arch's shoulder is covered.
const SHOULDER_M: f64 = 0.6;
/// Per metre along the tunnel its slope steepens by this at most (1 / run).
const STEEPEN: f64 = 0.12;
/// Its grid across the tunnel (m), and how far it reaches beside the tube.
const ACROSS_M: f64 = 1.0;
const REACH_M: f64 = 24.0;
/// It goes on into the hill until the ground has covered the tube over this
/// many samples ([`tn::STEP_M`]).
const COVERED_SAMPLES: usize = 5;
/// A portal's frame stands up to this far before its roofed section (m).
const FRAME_OUT_M: f64 = 4.0;
/// Beside another road it begins this far from the road's edge (m), and
/// rises from there at one to one.
const ROAD_FREE_M: f64 = 1.0;
/// It stays this far under another road's surface (m), and under a bridge.
const UNDER_ROAD_M: f64 = 0.35;
const UNDER_BRIDGE_M: f64 = 2.0;
/// It begins this far behind the portal's plane (m), where the road ends.
const BEHIND_M: f64 = 0.1;
/// Between its points it is looked at every so many metres, and may lie this
/// much over what it may there (m): still under the road.
const LOOK_M: f64 = 0.25;
const OVER_M: f64 = 0.25;
/// A square this little over the tunnel's road (m) is the road's own, in the
/// tube; a higher one lies over the tunnel, if only right on its roof.
const OWN_M: f64 = 2.2;
/// Where the ground is higher the earth lies this far under it (m); where
/// it goes under the ground beside the tube, up to this far.
const HIDDEN_M: f64 = 0.15;
const DIP_M: f64 = 1.0;
/// Drawn is what lies over the ground by this somewhere (m); its end lies
/// this far under it at least, also between its points.
const DRAWN_M: f64 = 0.02;
const TUCKED_M: f64 = 0.05;
/// It ends this far from a building (m).
const HOUSE_FREE_M: f64 = 1.0;
/// On the tube it lies this much over its outside (m): against its bare part
/// it is closed.
const ON_TUBE_M: f64 = 0.02;
/// An end of the earth this much over the ground hangs in the air (m).
pub const RIM_LEAST_M: f64 = 0.4;
/// The frame hides the earth's front this far beside the tube (m).
const FRAME_RIM_M: f64 = 0.85;
/// The wall to the front stands this much over the earth and reaches this
/// deep into the ground (m).
const FACE_OVER_M: f64 = 0.15;
const FACE_FOOT_M: f64 = 0.8;
/// The bare tube is measured this far behind a portal (m).
pub const BARE_REACH_M: f64 = 40.0;

/// The earth over the ends of one tunnel, in the package's metres.
#[derive(Debug, Clone, Default)]
pub struct Earth {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    /// The concrete wall beside the frames.
    pub face: MeshArrays,
    /// Its triangles before they were cut out of the rooms of other ways
    /// ([`Self::keep_out`]), and the edges along which it ends at one of
    /// those now, where no lining of another tunnel closes it: both for
    /// [`rims`].
    whole: Vec<u32>,
    ends: Vec<[Vec3; 2]>,
    /// The triangles over each cell of 2 m, for [`Self::height`].
    cells: HashMap<(i32, i32), Vec<u32>>,
}

const CELL_M: f32 = 2.0;

impl Earth {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    fn tri(&self, t: u32) -> [Vec3; 3] {
        let t = 3 * t as usize;
        [0, 1, 2].map(|k| Vec3::from(self.positions[self.indices[t + k] as usize]))
    }

    /// The earth's height at (x, z), where there is some.
    pub fn height(&self, x: f64, z: f64) -> Option<f64> {
        let q = Vec2::new(x as f32, z as f32);
        let c = (q / CELL_M).floor();
        let near = self.cells.get(&(c.x as i32, c.y as i32))?;
        near.iter()
            .filter_map(|&t| height_in(&self.tri(t), q))
            .max_by(f32::total_cmp)
            .map(f64::from)
    }

    /// Cuts it out of the clear rooms of the ways beside the tunnel
    /// ([`crate::tunnel_clear`]).
    fn keep_out(&mut self, rooms: &crate::tunnel_clear::Rooms) {
        self.whole = self.indices.clone();
        if rooms.is_empty() {
            return;
        }
        use crate::tunnel_clear::Keep;
        let cut = rooms.cutter(0.0);
        let mut m = MeshArrays {
            positions: std::mem::take(&mut self.positions),
            normals: std::mem::take(&mut self.normals),
            indices: std::mem::take(&mut self.indices),
            ..Default::default()
        };
        cut.cut_mesh(&mut m, None, &|_| Keep::Nothing);
        cut.cut_mesh(&mut self.face, None, &|_| Keep::Nothing);
        let lined = rooms.insides();
        self.ends = (cut.ends(&m).into_iter())
            .filter(|[a, b]| !lined.holds((*a + *b) / 2.0, 0.02))
            .map(|e| e.map(|p| p.as_vec3()))
            .collect();
        (self.positions, self.normals, self.indices) = (m.positions, m.normals, m.indices);
    }

    fn index(&mut self) {
        for t in 0..(self.indices.len() / 3) as u32 {
            let v = self.tri(t);
            let (lo, hi) = (
                v[0].min(v[1]).min(v[2]) / CELL_M,
                v[0].max(v[1]).max(v[2]) / CELL_M,
            );
            for i in lo.x.floor() as i32..=hi.x.floor() as i32 {
                for k in lo.z.floor() as i32..=hi.z.floor() as i32 {
                    self.cells.entry((i, k)).or_default().push(t);
                }
            }
        }
    }

    /// The meshes to draw with the tiles' terrain materials: each triangle
    /// with the tile its middle lies in, textured across the tile.
    pub fn by_tile(&self, tile_m: f64) -> BTreeMap<TileKey, MeshArrays> {
        let mut out: BTreeMap<TileKey, (MeshArrays, HashMap<u32, u32>)> = BTreeMap::new();
        for t in self.indices.as_chunks::<3>().0 {
            let v = t.map(|i| self.positions[i as usize]);
            let mid = [0, 2].map(|k| f64::from(v[0][k] + v[1][k] + v[2][k]) / 3.0);
            let key = TileKey::containing(mid, tile_m);
            let o = key.origin(tile_m);
            let (m, seen) = out.entry(key).or_default();
            for i in *t {
                let at = *seen.entry(i).or_insert_with(|| {
                    let p = self.positions[i as usize];
                    m.positions.push(p);
                    m.normals.push(self.normals[i as usize]);
                    m.colors.push([1.0; 4]);
                    m.uvs.push([
                        ((f64::from(p[0]) - o[0]) / tile_m) as f32,
                        ((f64::from(p[2]) - o[1]) / tile_m) as f32,
                    ]);
                    m.uvs_b.push([0.0; 2]);
                    m.positions.len() as u32 - 1
                });
                m.indices.push(at);
            }
        }
        out.into_iter().map(|(k, (m, _))| (k, m)).collect()
    }
}

/// The height of triangle `v` at `q` in plan, where it lies over it.
fn height_in(v: &[Vec3; 3], q: Vec2) -> Option<f32> {
    let (a, b, c) = (v[0].xz(), v[1].xz(), v[2].xz());
    let d = (b - a).perp_dot(c - a);
    if d.abs() < 1e-9 {
        return None;
    }
    let (u, w) = ((q - a).perp_dot(c - a) / d, (b - a).perp_dot(q - a) / d);
    (u >= -1e-4 && w >= -1e-4 && u + w <= 1.0002)
        .then(|| v[0].y + (v[1].y - v[0].y) * u + (v[2].y - v[0].y) * w)
}

/// A road in the open near a portal: its line with heights.
struct Road {
    points: Vec<([f64; 2], f64)>,
    half: f64,
    bridge: bool,
}

/// The roads in the open near `at` but the tunnel `edge`.
fn roads_near(pkg: &WorldPackage, g: &RoadGraph, edge: u32, at: [f64; 2], r: f64) -> Vec<Road> {
    let stored = pkg.look.tunnels.as_ref();
    let mut out = Vec::new();
    for (i, e) in g.edges.iter().enumerate() {
        if i as u32 == edge || e.points.len() < 2 || e.profile.is_empty() {
            continue;
        }
        let (mut lo, mut hi) = (e.points[0], e.points[0]);
        for p in &e.points {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        if (0..2).any(|k| at[k] < lo[k] - r || at[k] > hi[k] + r) {
            continue;
        }
        let sections = stored
            .filter(|_| e.tunnel)
            .and_then(|t| t.edges.get(&e.id.0));
        // (In its own tube a road is no ground's concern.)
        let open = |s: f64| {
            !e.tunnel
                || sections.is_some_and(|l| {
                    l.iter()
                        .any(|x| x.from <= s && s <= x.to && !roofed(x.kind))
                })
        };
        let len = e.length_m();
        let n = (len / tn::STEP_M).ceil().max(1.0) as usize;
        let mut run: Vec<([f64; 2], f64)> = Vec::new();
        let mut flush = |run: &mut Vec<([f64; 2], f64)>| {
            if run.len() >= 2 {
                out.push(Road {
                    points: std::mem::take(run),
                    half: e.width_m / 2.0,
                    bridge: e.bridge,
                });
            }
            run.clear();
        };
        for k in 0..=n {
            let s = len * k as f64 / n as f64;
            let (p, _) = tn::point_dir(&e.points, s);
            let near = (p[0] - at[0]).hypot(p[1] - at[1]) < r + 2.0 * tn::STEP_M;
            match e.height_at(s).filter(|_| near && open(s)) {
                Some(y) => run.push((p, y)),
                None => flush(&mut run),
            }
        }
        flush(&mut run);
    }
    out
}

/// How high earth may lie at `q` beside `roads`. A road's end within a metre
/// of one of the `portals` is the one the tunnel goes on as: it takes no room behind the
/// portal's plane. `between` the earth's points it counts only where it lies
/// (turning off right at the frame it leaves the tube's corner bare else).
fn limit<'a>(
    roads: impl IntoIterator<Item = &'a Road>,
    portals: &[[f64; 2]],
    q: [f64; 2],
    between: bool,
) -> f64 {
    let mut top = f64::INFINITY;
    let at_portal = |p: [f64; 2]| (portals.iter()).any(|o| (p[0] - o[0]).hypot(p[1] - o[1]) < 1.0);
    for r in roads {
        // The road's nearest point: its distance and its height there.
        let mut near: Option<(f64, f64)> = None;
        let mut goes_on = false;
        for (k, w) in r.points.windows(2).enumerate() {
            let ((a, ya), (b, yb)) = (w[0], w[1]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let l2 = (d[0] * d[0] + d[1] * d[1]).max(1e-9);
            let t = ((q[0] - a[0]) * d[0] + (q[1] - a[1]) * d[1]) / l2;
            // (Right beside its first metres stands the portal's frame.)
            let first = |t: f64| t * l2.sqrt() < FRAME_OUT_M;
            let beside = |p: [f64; 2]| (p[0] - q[0]).hypot(p[1] - q[1]) > r.half + 1.3;
            let t = t.clamp(0.0, 1.0);
            let on = [a[0] + d[0] * t, a[1] + d[1] * t];
            let off = (on[0] - q[0]).hypot(on[1] - q[1]);
            let last = k + 2 == r.points.len();
            let past = (k == 0 && at_portal(a) && (t < 1e-6 || first(t) && beside(on)))
                || (last && at_portal(b) && (t > 1.0 - 1e-6 || first(1.0 - t) && beside(on)));
            if near.is_none_or(|n| off <= n.0) {
                near = Some((off, ya + (yb - ya) * t));
                goes_on = past;
            }
        }
        let Some((off, y)) = near.filter(|_| !goes_on) else {
            continue;
        };
        let ends = [r.points.first(), r.points.last()];
        let here = ends.into_iter().flatten().any(|(p, _)| at_portal(*p));
        if between && here && off > r.half + 0.2 {
            continue;
        }
        let beside = off - r.half - ROAD_FREE_M;
        let under = if r.bridge {
            UNDER_BRIDGE_M
        } else {
            UNDER_ROAD_M
        };
        // (A bridge high over the tunnel is over the earth, not beside.)
        if r.bridge && beside > 0.0 {
            continue;
        }
        top = top.min(y - under + beside.max(0.0));
    }
    top
}

/// What keeps the earth down near a portal: the roads in the open and the
/// squares over the tunnel, as drawn.
struct Above {
    roads: Vec<Road>,
    portals: Vec<[f64; 2]>,
    squares: Vec<Square>,
    houses: Vec<Vec<[f32; 2]>>,
}

/// A square kept with the box round its surface.
struct Square {
    surface: Arc<PlaceSurface>,
    lo: [f64; 2],
    hi: [f64; 2],
}

impl Square {
    fn new(surface: Arc<PlaceSurface>) -> Self {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for v in &surface.vertices {
            for (k, x) in [v[0], v[2]].into_iter().enumerate() {
                lo[k] = lo[k].min(x);
                hi[k] = hi[k].max(x);
            }
        }
        Self { surface, lo, hi }
    }

    fn holds(&self, q: [f64; 2], r: f64) -> bool {
        (0..2).all(|k| q[k] >= self.lo[k] - r && q[k] <= self.hi[k] + r)
    }
}

/// The roads whose surface may lie in each cell of [`NEAR_M`].
type Near = HashMap<(i32, i32), Vec<usize>>;
const NEAR_M: f64 = 4.0;

fn near_cell(q: [f64; 2]) -> (i32, i32) {
    let c = q.map(|x| (x / NEAR_M).floor() as i32);
    (c[0], c[1])
}

impl Above {
    /// How high earth may lie at `q`, over the tunnel's road at `road_y`.
    fn limit(&self, q: [f64; 2], road_y: f64) -> f64 {
        if self.at_house(q) {
            return f64::NEG_INFINITY;
        }
        let top = limit(self.roads.iter(), &self.portals, q, false);
        self.squares_limit(q, road_y, top)
    }

    fn at_house(&self, q: [f64; 2]) -> bool {
        const R: f64 = HOUSE_FREE_M;
        (self.houses.iter()).any(|h| {
            [[0.0, 0.0], [R, 0.0], [-R, 0.0], [0.0, R], [0.0, -R]]
                .iter()
                .any(|d| {
                    let p = [q[0] + d[0], q[1] + d[1]].map(|a| a as f32);
                    ocw_world::ortho::point_in_ring(p, h)
                })
        })
    }

    fn squares_limit(&self, q: [f64; 2], road_y: f64, mut top: f64) -> f64 {
        let r = ROAD_FREE_M;
        for s in self.squares.iter().filter(|s| s.holds(q, r)) {
            for d in [[0.0, 0.0], [r, 0.0], [-r, 0.0], [0.0, r], [0.0, -r]] {
                let y = s.surface.height_at([q[0] + d[0], q[1] + d[1]]);
                if let Some(y) = y.filter(|y| *y > road_y + OWN_M) {
                    top = top.min(y - UNDER_ROAD_M);
                }
            }
        }
        top
    }

    /// The roads by cell (their points are [`tn::STEP_M`] apart).
    fn near(&self) -> Near {
        let mut out = Near::new();
        for (i, r) in self.roads.iter().enumerate() {
            let n = ((r.half + ROAD_FREE_M + tn::STEP_M) / NEAR_M).ceil() as i32;
            for (p, _) in &r.points {
                let c = near_cell(*p);
                for x in c.0 - n..=c.0 + n {
                    for z in c.1 - n..=c.1 + n {
                        let l = out.entry((x, z)).or_default();
                        if l.last() != Some(&i) {
                            l.push(i);
                        }
                    }
                }
            }
        }
        out
    }

    /// [`Self::limit`] between the earth's points, of the roads there alone.
    fn between(&self, near: &Near, q: [f64; 2], road_y: f64) -> f64 {
        let l = near.get(&near_cell(q)).map_or(&[][..], Vec::as_slice);
        let roads = l.iter().map(|i| &self.roads[*i]);
        self.squares_limit(q, road_y, limit(roads, &self.portals, q, true))
    }

    /// Lowers the earth's points where it would lie over a road between
    /// them: a path is narrower than its cells.
    fn keep_under(&self, rows: &[Row], grid: &mut [Vec<Point>]) {
        let near = self.near();
        for i in 0..grid.len().saturating_sub(1) {
            for k in 0..grid[i].len() - 1 {
                for t in cell(i, k) {
                    if t.iter().all(|x| grid[x.0][x.1].over() < 0.02) {
                        continue;
                    }
                    let v = t.map(|x| grid[x.0][x.1].at);
                    let long = (v[1] - v[0]).xz().length().max((v[2] - v[0]).xz().length());
                    let n = (f64::from(long) / LOOK_M).ceil().max(1.0) as usize;
                    let mut down = 0.0f64;
                    for a in 0..=n {
                        for b in 0..=n - a {
                            let [a, b] = [a, b].map(|x| x as f32 / n as f32);
                            let p = v[0] + (v[1] - v[0]) * a + (v[2] - v[0]) * b;
                            let most =
                                self.between(&near, [p.x, p.z].map(f64::from), rows[i].road_y);
                            down = down.max(f64::from(p.y) - most - OVER_M);
                        }
                    }
                    if down > 0.0 {
                        for x in t {
                            grid[x.0][x.1].at.y -= down as f32;
                        }
                    }
                }
            }
        }
    }
}

/// The two triangles of the earth's grid from (i, k).
fn cell(i: usize, k: usize) -> [[(usize, usize); 3]; 2] {
    [
        [(i, k), (i, k + 1), (i + 1, k)],
        [(i, k + 1), (i + 1, k + 1), (i + 1, k)],
    ]
}

/// A point of the earth's grid.
struct Point {
    at: Vec3,
    ground: f64,
    /// The tube's outside there; none beside the tube.
    tube: Option<f64>,
    /// In the tube, where it is bare: not drawn.
    bare: bool,
    /// Beside the tube, but lower than its roof's edge: what lies on the roof
    /// does not go on to there.
    low: bool,
}

impl Point {
    /// How far it lies over the ground (m), NaN in the tube.
    fn over(&self) -> f64 {
        if self.bare {
            f64::NAN
        } else {
            f64::from(self.at.y) - self.ground
        }
    }
}

/// The tube's roof over the road at lateral offset `l` (m).
fn roof(kind: SectionKind, l: f64, half: f64) -> f64 {
    match kind {
        SectionKind::Box => tn::BOX_ROOF_M,
        _ => tn::roof_height(l, half),
    }
}

/// The earth beside the tube on one side of a row.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Side {
    /// Its height over the road at the tube's edge (m) …
    edge: f64,
    /// … and how far it falls off by a metre.
    run: f64,
}

/// A row of the earth across the tunnel.
#[derive(Clone, Copy)]
struct Row {
    p: [f64; 2],
    road_y: f64,
    /// Out of the tunnel.
    dir: [f64; 2],
    half: f64,
    kind: SectionKind,
}

impl Row {
    fn at(&self, l: f64) -> [f64; 2] {
        [self.p[0] - self.dir[1] * l, self.p[1] + self.dir[0] * l]
    }

    /// The tube's edge on its outside (m beside the road's middle).
    fn edge(&self) -> f64 {
        self.half + f64::from(crate::tunnel_mesh::SHELL_M)
    }

    /// How high the earth stands at the tube's edge that covers it whole
    /// (m over the road).
    fn whole(&self) -> f64 {
        roof(self.kind, self.half, self.half) + DEPTH_M + SHOULDER_M
    }

    /// The side `sign` with the earth from `s` on: whether it meets the
    /// ground within its reach, and never stands high over it.
    fn meets(&self, pkg: &WorldPackage, above: &Above, sign: f64, s: Side) -> bool {
        let most = self.whole() + DEEP_M;
        for k in 0..=(REACH_M / ACROSS_M) as usize {
            let beside = k as f64 * ACROSS_M;
            let q = self.at(sign * (self.edge() + beside));
            let Some(ground) = pkg.surface_height(q[0], q[1]) else {
                return true;
            };
            let y = (self.road_y + s.at(beside)).min(above.limit(q, self.road_y));
            if y <= ground {
                return true;
            }
            if y - ground > most || y < self.road_y - FOOT_M {
                return false;
            }
        }
        false
    }

    /// The highest earth on side `sign` that meets the ground, as gently
    /// falling as that allows.
    fn side(&self, pkg: &WorldPackage, above: &Above, sign: f64) -> Side {
        let q = self.at(sign * self.edge());
        let ground = pkg.surface_height(q[0], q[1]).unwrap_or(self.road_y) - self.road_y;
        let edge = self.whole();
        let none = Side {
            edge: ground.min(edge),
            run: STEEPEST,
        };
        let full = RUNS.map(|run| Side { edge, run });
        let lower = (1..200)
            .map(|k| edge - 0.25 * f64::from(k))
            .take_while(|e| *e > none.edge)
            .map(|edge| Side {
                edge,
                run: STEEPEST,
            });
        (full.into_iter().chain(lower))
            .find(|s| self.meets(pkg, above, sign, *s))
            .unwrap_or(none)
    }
}

impl Side {
    /// The earth's height over the road `beside` the tube's edge (m).
    fn at(&self, beside: f64) -> f64 {
        self.edge - (beside - SHOULDER_M).max(0.0) / self.run
    }
}

/// The row right behind the plane of mouth `m`.
fn first_row(m: &Mouth) -> Option<Row> {
    let x = m.road.first()?;
    Some(Row {
        p: [0, 1].map(|k| x.p[k] - BEHIND_M * x.dir[k]),
        road_y: x.road_y,
        dir: x.dir,
        half: x.half,
        kind: m.kind,
    })
}

/// The rows behind mouth `m` of `t`, from its plane into the hill, as far as
/// the ground does not cover the tube: there the earth ends on it. Or up to
/// the plane of another mouth, with that mouth's place in the list.
fn rows(t: &PackageTunnel, m: &Mouth) -> (Vec<Row>, Option<usize>) {
    let Some(first) = first_row(m) else {
        return (Vec::new(), None);
    };
    let mut out = vec![first];
    let kind_at = |s: f64| {
        (t.sections.iter())
            .find(|k| s >= k.from - 1e-6 && s <= k.to + 1e-6)
            .map(|k| k.kind)
            .filter(|k| roofed(*k))
    };
    let mut inwards: Vec<_> = (t.samples.iter())
        .filter(|x| (m.s - x.s) * m.out > 0.3)
        .collect();
    if m.out > 0.0 {
        inwards.reverse();
    }
    let mut covered = 0;
    let mut last = m.s;
    for x in inwards {
        // (The frame may stand a little out of the roofed section.)
        let near = (m.s - x.s).abs() < FRAME_OUT_M;
        let Some(kind) = kind_at(x.s).or(near.then_some(m.kind)) else {
            break;
        };
        last = x.s;
        out.push(Row {
            p: x.p,
            road_y: x.road_y,
            dir: x.dir.map(|v| v * m.out),
            half: x.half,
            kind,
        });
        let deep = x.cover_for(kind) > 1.0 && x.side.iter().all(|s| *s > tn::CROWN_M);
        covered = if deep { covered + 1 } else { 0 };
        if covered >= COVERED_SAMPLES {
            break;
        }
    }
    if covered >= COVERED_SAMPLES {
        return (out, None);
    }
    let other = (t.mouths.iter()).position(|o| {
        roofed(o.kind) && (o.s - m.s) * m.out < 0.0 && (o.s - last).abs() < FRAME_OUT_M
    });
    // (Rows past its plane or right at it are not needed.)
    if let Some((o, end)) = other.and_then(|i| Some((&t.mouths[i], first_row(&t.mouths[i])?))) {
        let out_of = o.road[0].dir;
        while out.len() > 1
            && out.last().is_some_and(|r| {
                (r.p[0] - end.p[0]) * out_of[0] + (r.p[1] - end.p[1]) * out_of[1] > -0.3
            })
        {
            out.pop();
        }
        out.push(Row {
            dir: end.dir.map(|v| -v),
            ..end
        });
    }
    (out, other)
}

/// The earth's sides along `rows`: between two rows it falls no more steeply
/// than to the sides.
fn sides(pkg: &WorldPackage, above: &Above, rows: &[Row], ends: bool) -> Vec<[Side; 2]> {
    let mut out: Vec<[Side; 2]> = (rows.iter())
        .map(|r| [-1.0, 1.0].map(|sign| r.side(pkg, above, sign)))
        .collect();
    if let (true, Some(r), Some(l)) = (ends, rows.last(), out.last_mut()) {
        for (s, sign) in l.iter_mut().zip([-1.0, 1.0]) {
            let q = r.at(sign * r.edge());
            let ground = pkg.surface_height(q[0], q[1]).unwrap_or(r.road_y) - r.road_y;
            s.edge = s.edge.min(ground);
        }
    }
    let n = out.len();
    let far = |a: usize, b: usize| {
        let (a, b) = (rows[a].p, rows[b].p);
        (a[0] - b[0]).hypot(a[1] - b[1])
    };
    let forth = (1..n).map(|i| (i, i - 1));
    let back = (1..n).rev().map(|i| (i - 1, i));
    for (i, from) in forth.chain(back) {
        let d = far(i, from);
        let next = out[from];
        for (s, o) in out[i].iter_mut().zip(next) {
            s.edge = s.edge.min(o.edge + d / STEEPEST);
            s.run = s.run.min(1.0 / (1.0 / o.run - STEEPEN * d).max(1e-3));
        }
    }
    out
}

/// The earth over the ends of tunnel `edge` of `pkg`, drawn as `t` (in the
/// package's metres), under the roads as `pj` draws them.
pub fn earth(
    pkg: &WorldPackage,
    pj: Option<&PackageJunctions>,
    edge: u32,
    t: &PackageTunnel,
) -> Earth {
    let mut out = Earth::default();
    let Some(g) = pkg.graph.as_deref() else {
        return out;
    };
    // Mouths another one's earth has come out at.
    let mut done = vec![false; t.mouths.len()];
    for (i, m) in t.mouths.iter().enumerate() {
        if roofed(m.kind) && !done[i] {
            let other = over_mouth(pkg, g, pj, edge, t, m, &mut out);
            if let Some(other) = other {
                done[other] = true;
            }
        }
    }
    out.keep_out(&t.rooms);
    out.index();
    out
}

/// The earth from mouth `m` on; if it goes on to another mouth, which.
fn over_mouth(
    pkg: &WorldPackage,
    g: &RoadGraph,
    pj: Option<&PackageJunctions>,
    edge: u32,
    t: &PackageTunnel,
    m: &Mouth,
    out: &mut Earth,
) -> Option<usize> {
    let (rows, other) = rows(t, m);
    let ends = other.is_none();
    let (first, last) = (rows.first()?, rows.last()?);
    if rows.len() < 2 {
        return None;
    }
    let portal = first.p;
    let long = (last.p[0] - portal[0]).hypot(last.p[1] - portal[1]);
    let mid = [0, 1].map(|k| (portal[k] + last.p[k]) / 2.0);
    let r = long / 2.0 + REACH_M + 15.0;
    let near =
        [-r, r].map(|d| TileKey::containing([mid[0] + d, mid[1] + d], f64::from(pkg.tile_size_m)));
    let mut squares: Vec<Square> = Vec::new();
    for x in near[0].x..=near[1].x {
        for z in near[0].z..=near[1].z {
            for s in pj.map_or_else(Vec::new, |pj| pj.place_surfaces_near(g, TileKey { x, z })) {
                if !squares.iter().any(|o| Arc::ptr_eq(&o.surface, &s)) {
                    squares.push(Square::new(s));
                }
            }
        }
    }
    let above = Above {
        roads: roads_near(pkg, g, edge, mid, r),
        portals: if ends {
            vec![portal]
        } else {
            vec![portal, last.p]
        },
        squares,
        houses: houses_near(pkg, mid, r),
    };
    let sides = sides(pkg, &above, &rows, ends);
    let grid = grid(pkg, &above, &rows, &sides, ends);
    let n = grid[0].len() - 1;
    let base = out.positions.len() as u32;
    let w = n as u32 + 1;
    for (i, row) in grid.iter().enumerate() {
        for (k, v) in row.iter().enumerate() {
            let at = |i: usize, k: usize| grid[i][k].at;
            let along = at((i + 1).min(grid.len() - 1), k) - at(i.saturating_sub(1), k);
            let side = at(i, (k + 1).min(n)) - at(i, k.saturating_sub(1));
            let up = along.cross(side);
            let up = if up.y < 0.0 { -up } else { up };
            out.positions.push(v.at.to_array());
            out.normals.push(up.normalize_or(Vec3::Y).to_array());
        }
    }
    for i in 0..grid.len() - 1 {
        for k in 0..n {
            let v = |i: usize, k: usize| (i as u32) * w + k as u32;
            for t in cell(i, k) {
                // Only what lies over the ground somewhere.
                let over = t.map(|x| grid[x.0][x.1].over());
                if over.iter().all(|o| *o < DRAWN_M) || over.iter().any(|o| o.is_nan()) {
                    continue;
                }
                let of = t.map(|x| &grid[x.0][x.1]);
                if of.iter().any(|p| p.low) && of.iter().any(|p| p.tube.is_some()) {
                    continue;
                }
                let p = t.map(|x| grid[x.0][x.1].at);
                let up = (p[1] - p[0]).cross(p[2] - p[0]).y;
                if up.abs() < 1e-6 {
                    continue;
                }
                let i = t.map(|x| base + v(x.0, x.1));
                out.indices
                    .extend(if up > 0.0 { i } else { [i[0], i[2], i[1]] });
            }
        }
    }
    face(first, &grid[0], &mut out.face);
    if !ends {
        // (Seen from out there, left is right.)
        let mut points = grid.into_iter().next_back()?;
        points.reverse();
        let end = Row {
            dir: last.dir.map(|v| -v),
            ..*last
        };
        face(&end, &points, &mut out.face);
    }
    other
}

/// The buildings within `r` of `at`.
fn houses_near(pkg: &WorldPackage, at: [f64; 2], r: f64) -> Vec<Vec<[f32; 2]>> {
    let near = |o: &[[f32; 2]]| {
        o.iter()
            .any(|p| (f64::from(p[0]) - at[0]).hypot(f64::from(p[1]) - at[1]) < r)
    };
    let size = f64::from(pkg.tile_size_m);
    let k = [-r, r].map(|d| TileKey::containing([at[0] + d, at[1] + d], size));
    let tiles = (k[0].x - 1..=k[1].x + 1)
        .flat_map(|x| (k[0].z - 1..=k[1].z + 1).map(move |z| TileKey { x, z }));
    (tiles.filter_map(|k| pkg.buildings.as_ref()?.get(&k)))
        .flatten()
        .filter(|b| near(&b.outline))
        .map(|b| b.outline.clone())
        .collect()
}

/// The earth's points: on each row over the tube and to both sides of it.
/// `ends`: the last row lies under the ground.
fn grid(
    pkg: &WorldPackage,
    above: &Above,
    rows: &[Row],
    sides: &[[Side; 2]],
    ends: bool,
) -> Vec<Vec<Point>> {
    let beside = (REACH_M / ACROSS_M) as usize;
    let inner = (2.0 * rows[0].half / ACROSS_M).ceil().max(2.0) as usize;
    let mut grid: Vec<Vec<Point>> = Vec::new();
    for (i, (r, sides)) in rows.iter().zip(sides).enumerate() {
        let last = ends && i + 1 == rows.len();
        let ground = |q: [f64; 2]| pkg.surface_height(q[0], q[1]).unwrap_or(f64::INFINITY);
        let point = |q: [f64; 2], y: f64, ground: f64, tube: Option<f64>| Point {
            at: Vec3::new(
                q[0] as f32,
                (if ground.is_finite() { y } else { r.road_y }) as f32,
                q[1] as f32,
            ),
            ground,
            tube,
            bare: false,
            low: false,
        };
        let wall = r.road_y + roof(r.kind, r.half, r.half) - 0.05;
        // From the tube's edge out: over once it has met the ground.
        let side = |k: usize, sign: f64| -> Vec<Point> {
            let mut met = last;
            (0..=beside)
                .map(|b| {
                    let q = r.at(sign * (r.edge() + ACROSS_M * b as f64));
                    let g = ground(q);
                    let y =
                        (r.road_y + sides[k].at(ACROSS_M * b as f64)).min(above.limit(q, r.road_y));
                    let mut p = if met {
                        point(q, g - HIDDEN_M, g, None)
                    } else {
                        point(q, y.max(g - DIP_M), g, None)
                    };
                    met |= y <= g;
                    p.low = b == 0 && y < wall && g < wall;
                    p
                })
                .collect()
        };
        let mut row = side(0, -1.0);
        row.reverse();
        for k in 1..inner {
            let l = r.half * (2.0 * k as f64 / inner as f64 - 1.0);
            let q = r.at(l);
            let g = ground(q);
            let tube = r.road_y + roof(r.kind, l, r.half) + f64::from(crate::tunnel_mesh::SHELL_M);
            // Over the whole roof, or up from a side that is lower.
            let mut top = r.road_y + roof(r.kind, l, r.half) + DEPTH_M;
            for (s, d) in sides.iter().zip([r.half + l, r.half - l]) {
                if s.edge < r.whole() - 1e-6 {
                    top = top.min(r.road_y + s.edge + d / STEEPEST);
                }
            }
            let top = if last { f64::NEG_INFINITY } else { top };
            let y = top.min(above.limit(q, r.road_y)).max(g - HIDDEN_M);
            // (Hidden under the ground, but not down into the tube.)
            let y = if g > tube { y.max(tube) } else { y };
            row.push(point(q, y, g, Some(tube)));
        }
        row.extend(side(1, 1.0));
        grid.push(row);
    }
    above.keep_under(rows, &mut grid);
    for p in grid.iter_mut().flatten() {
        let y = f64::from(p.at.y);
        p.bare = p.tube.is_some_and(|t| y < t - 0.01 && y > p.ground);
    }
    lean(rows, above, &mut grid);
    tuck_in(pkg, &mut grid);
    grid
}

/// Closes the earth against the tube's bare part: a point in the tube beside
/// earth lies on its outside.
fn lean(rows: &[Row], above: &Above, grid: &mut [Vec<Point>]) {
    let (n, w) = (grid.len(), grid[0].len());
    let mut on = Vec::new();
    for i in 0..n {
        for k in 1..w - 1 {
            let (true, Some(tube)) = (grid[i][k].bare, grid[i][k].tube) else {
                continue;
            };
            let earth = |i: usize, k: usize| {
                let p = &grid[i][k];
                !p.bare && !p.low && p.over() > 0.02
            };
            let near = (i.saturating_sub(1)..=(i + 1).min(n - 1))
                .any(|a| (k - 1..=k + 1).any(|b| earth(a, b)));
            let q = [grid[i][k].at.x, grid[i][k].at.z].map(f64::from);
            if near && tube + ON_TUBE_M < above.limit(q, rows[i].road_y) {
                on.push((i, k, tube + ON_TUBE_M));
            }
        }
    }
    for (i, k, y) in on {
        grid[i][k].at.y = y as f32;
        grid[i][k].bare = false;
    }
    // Where it stays bare the earth beside it goes no higher than its wall.
    let beside = (REACH_M / ACROSS_M) as usize;
    for (r, row) in rows.iter().zip(grid) {
        let wall = (r.road_y + roof(r.kind, r.half, r.half) + ON_TUBE_M) as f32;
        for (k, tube) in [(beside, beside + 1), (w - 1 - beside, w - 2 - beside)] {
            if row[tube].bare {
                row[k].at.y = row[k].at.y.min(wall.max((row[k].ground - DIP_M) as f32));
            }
        }
    }
}

/// The wall that holds the earth back to the front beside the frame, on both
/// sides down to where the earth (its first row, `points`) meets the ground.
fn face(r: &Row, points: &[Point], out: &mut MeshArrays) {
    const STEP_M: f64 = 0.5;
    const V: f32 = 0.42;
    let out_dir = Vec3::new(r.dir[0] as f32, 0.0, r.dir[1] as f32);
    let beside = (REACH_M / ACROSS_M) as usize;
    let col = |l: f64| {
        // Between two points beside the tube.
        let t = ((l.abs() - r.edge()) / ACROSS_M).max(0.0);
        let b = (t as usize).min(beside - 1);
        let of = |b: usize| match l < 0.0 {
            true => &points[beside - b],
            false => &points[points.len() - 1 - beside + b],
        };
        let mix = |f: &dyn Fn(&Point) -> f64| {
            let (a, c) = (f(of(b)), f(of(b + 1)));
            a + (c - a) * (t - b as f64)
        };
        let (earth, ground) = (mix(&|p| f64::from(p.at.y)), mix(&|p| p.ground));
        let q = r.at(l);
        (ground.is_finite() && earth > ground + 0.02).then(|| {
            let at = |y: f64| Vec3::new(q[0] as f32, y as f32, q[1] as f32);
            [at(ground - FACE_FOOT_M), at(earth + FACE_OVER_M)]
        })
    };
    let n = (REACH_M / STEP_M) as usize;
    for side in [-1.0, 1.0] {
        let from = r.half + FRAME_RIM_M - 0.2;
        for k in 0..n {
            let l = |k: usize| side * (from + STEP_M * k as f64);
            let (Some(a), Some(b)) = (col(l(k)), col(l(k + 1))) else {
                break;
            };
            // The face, its top, its back.
            let deep = out_dir * -0.3;
            let c = [V * 1.02, V, V * 0.95, 1.0];
            for (v, n) in [
                ([a[0], a[1], b[0], b[1]], out_dir),
                ([a[1], a[1] + deep, b[1], b[1] + deep], Vec3::Y),
                (
                    [a[1] + deep, a[0] + deep, b[1] + deep, b[0] + deep],
                    -out_dir,
                ),
            ] {
                let base = out.positions.len() as u32;
                for (j, p) in v.into_iter().enumerate() {
                    out.positions.push(p.to_array());
                    out.normals.push(n.to_array());
                    out.colors.push(c);
                    let u = (STEP_M * (k as f64 + f64::from(j as u32 / 2)) / 4.0) as f32;
                    out.uvs.push([u, p.y / 4.0]);
                }
                // Wound the way it faces, on both sides of the tunnel: the
                // material turns the normal round by the side seen, and
                // every second wall was lit from below, a black stub on the
                // hill (Tenerife way 1154534472, the Steg tunnel).
                let of = |i: usize| Vec3::from(out.positions[base as usize + i]);
                let up = (of(1) - of(0)).cross(of(2) - of(0));
                let turns = match up.dot(n) >= 0.0 {
                    true => [0, 1, 2, 1, 3, 2],
                    false => [0, 2, 1, 1, 2, 3],
                };
                out.indices.extend(turns.map(|i| base + i));
            }
        }
    }
}

/// Puts the earth's end under the ground between its points too. They lie
/// [`HIDDEN_M`] under it, but where the terrain's triangles meet in a dip
/// the straight line from one to the next came out over it: a gap with a
/// black shadow in it, a metre long (the Steg tunnel's upper end, Tenerife
/// way 27375517).
fn tuck_in(pkg: &WorldPackage, grid: &mut [Vec<Point>]) {
    const LOOKS: usize = 4;
    let under = |p: &Point| !p.bare && p.ground.is_finite() && p.over() < DRAWN_M;
    let (n, w) = (grid.len(), grid[0].len());
    let mut down: HashMap<(usize, usize), f64> = HashMap::new();
    for i in 0..n {
        for k in 0..w {
            // (Its cells' edges: along, across, and the diagonal.)
            let next = [
                (i + 1 < n).then_some((i + 1, k)),
                (k + 1 < w).then_some((i, k + 1)),
                (i + 1 < n && k > 0).then(|| (i + 1, k - 1)),
            ];
            for o in next.into_iter().flatten() {
                let (a, b) = (&grid[i][k], &grid[o.0][o.1]);
                if !under(a) || !under(b) {
                    continue;
                }
                let over = (1..LOOKS)
                    .filter_map(|j| {
                        let q = a.at.lerp(b.at, j as f32 / LOOKS as f32);
                        let g = pkg.surface_height(f64::from(q.x), f64::from(q.z))?;
                        Some(f64::from(q.y) - g)
                    })
                    .fold(f64::NEG_INFINITY, f64::max);
                if over > -TUCKED_M {
                    for at in [(i, k), o] {
                        let d = down.entry(at).or_default();
                        *d = d.max(over + TUCKED_M);
                    }
                }
            }
        }
    }
    for ((i, k), d) in down {
        let p = &mut grid[i][k];
        let y = f64::from(p.at.y) - d;
        // (Not down into the tube.)
        p.at.y = p.tube.map_or(y, |t| y.max(t.min(f64::from(p.at.y)))) as f32;
    }
}

/// How much of the tube's outside lies in the open within [`BARE_REACH_M`]
/// behind mouth `m` (m²), with the ground alone and with the earth over it.
pub fn bare_m2(pkg: &WorldPackage, t: &PackageTunnel, m: &Mouth, earth: &Earth) -> [f64; 2] {
    let (rows, _) = rows(t, m);
    let mut out = [0.0; 2];
    let mut from = 0.0;
    for w in rows.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        let step = (b.p[0] - a.p[0]).hypot(b.p[1] - a.p[1]);
        from += step;
        if from > BARE_REACH_M {
            break;
        }
        let ring = crate::tunnel_mesh::outer_profile(
            a.half as f32,
            crate::tunnel_mesh::SHELL_M,
            a.kind == SectionKind::Box,
        );
        for s in ring.windows(2) {
            let wide = f64::from((s[1].0 - s[0].0).hypot(s[1].1 - s[0].1));
            // In pieces of some decimetres.
            let n = (wide / 0.5).ceil().max(1.0) as usize;
            for k in 0..n {
                let u = (k as f32 + 0.5) / n as f32;
                let l = f64::from(s[0].0 + (s[1].0 - s[0].0) * u);
                let h = f64::from(s[0].1 + (s[1].1 - s[0].1) * u);
                let (p, q) = (a.at(l), b.at(l));
                let x = [0, 1].map(|i| (p[i] + q[i]) / 2.0);
                let y = (a.road_y + b.road_y) / 2.0 + h;
                let area = step * wide / n as f64;
                let ground = pkg.surface_height(x[0], x[1]).unwrap_or(f64::INFINITY);
                if y > ground + 0.05 {
                    out[0] += area;
                    if earth.height(x[0], x[1]).is_none_or(|e| y > e + 0.05) {
                        out[1] += area;
                    }
                }
            }
        }
    }
    out
}

/// What the earth over `t` may lie on at `p`: the ground, or the tube.
fn lies_on(pkg: &WorldPackage, t: &PackageTunnel, p: [f64; 3]) -> f64 {
    let ground = pkg.surface_height(p[0], p[2]).unwrap_or(f64::INFINITY);
    let near = (t.samples.iter())
        .map(|x| ((x.p[0] - p[0]).hypot(x.p[1] - p[2]), x))
        .min_by(|a, b| a.0.total_cmp(&b.0));
    let tube = near.and_then(|(_, x)| {
        let l = (p[2] - x.p[1]) * x.dir[0] - (p[0] - x.p[0]) * x.dir[1];
        let kind = (t.sections.iter())
            .filter(|k| roofed(k.kind))
            .find(|k| (k.from - FRAME_OUT_M..=k.to + FRAME_OUT_M).contains(&x.s))?
            .kind;
        // (Against its wall as well as on its roof.)
        (l.abs() < x.half + 0.3).then(|| x.road_y + roof(kind, l, x.half) + SHOULDER_M)
    });
    tube.map_or(ground, |t| ground.max(t))
}

/// Where the earth over the tunnel `t` ends in the air: the middles of its
/// open edges [`RIM_LEAST_M`] or more over the ground and the tube, with how
/// far (m), but not at a portal's frame; and of its walls to the front that
/// are higher than one beside a road on the ground.
pub fn rims(pkg: &WorldPackage, t: &PackageTunnel, earth: &Earth) -> Vec<([f64; 3], f64)> {
    let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
    for t in earth.whole.as_chunks::<3>().0 {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            *edges.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    let at_frame = |p: [f64; 2]| {
        t.mouths.iter().filter(|m| roofed(m.kind)).any(|m| {
            m.road.first().is_some_and(|x| {
                let d = [p[0] - x.p[0], p[1] - x.p[1]];
                (d[0] * x.dir[0] + d[1] * x.dir[1]).abs() < 0.6
                    && d[0].hypot(d[1]) < REACH_M + x.half + 1.0
            })
        })
    };
    let open = (edges.into_iter().filter(|(_, n)| *n == 1))
        .map(|((a, b), _)| [a, b].map(|i| earth.positions[i as usize]));
    let ends = earth.ends.iter().map(|e| e.map(|p| p.to_array()));
    let mut out: Vec<([f64; 3], f64)> = Vec::new();
    for e in open.chain(ends) {
        let [a, b] = e.map(|p| p.map(f64::from));
        let mid = std::array::from_fn(|i| (a[i] + b[i]) / 2.0);
        if at_frame([mid[0], mid[2]]) {
            continue;
        }
        let over = [a, mid, b]
            .iter()
            .map(|p| p[1] - lies_on(pkg, t, *p))
            .fold(f64::INFINITY, f64::min);
        if over > RIM_LEAST_M {
            out.push((mid, over));
        }
    }
    // (Its foot stands in the ground.)
    let most = tn::BOX_ROOF_M.max(tn::CROWN_M) + DEPTH_M + SHOULDER_M + DEEP_M;
    for f in earth.face.indices.as_chunks::<3>().0 {
        let f = f.map(|i| Vec3::from(earth.face.positions[i as usize]));
        for (a, b) in [(f[0], f[1]), (f[1], f[2]), (f[2], f[0])] {
            let high = f64::from((b.y - a.y).abs()) - FACE_FOOT_M - FACE_OVER_M;
            if high > most && a.xz().distance(b.xz()) < 0.01 {
                let top = if a.y > b.y { a } else { b };
                out.push((top.to_array().map(f64::from), high));
            }
        }
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0[0].total_cmp(&b.0[0])));
    out
}

#[cfg(test)]
pub(crate) mod tests;
