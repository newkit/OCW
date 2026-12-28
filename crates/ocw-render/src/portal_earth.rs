//! The hill closes behind a tunnel's portal (spec 4.8.6 *The hill closes
//! behind a portal*). The terrain is a 5 m grid: one of its cells behind a
//! portal's frame lies partly under the road in front of it, and the rule
//! that no ground stands on a road pulls the whole cell down – the tube
//! then lies on the slope as a bare concrete pipe (the Steg tunnel's upper
//! end, Liechtenstein). The road stays free, and the hill is made up here:
//! earth over the tube from the frame's back into the slope, falling off to
//! the sides at 1:1.5 like a cut-and-cover tunnel's, in 1 m steps instead
//! of 5 m ones, ended beside every other road, with a low concrete wall to
//! the front beside the frame.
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
/// It falls off to the sides by one metre over this many.
const RUN: f64 = 1.5;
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
/// Where the ground is higher the earth lies this far under it (m).
const HIDDEN_M: f64 = 0.15;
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
/// of `portal` is the one the tunnel goes on as: it takes no room behind the
/// portal's plane. `between` the earth's points it counts only where it lies
/// (turning off right at the frame it leaves the tube's corner bare else).
fn limit<'a>(
    roads: impl IntoIterator<Item = &'a Road>,
    portal: [f64; 2],
    q: [f64; 2],
    between: bool,
) -> f64 {
    let mut top = f64::INFINITY;
    for r in roads {
        // The road's nearest point: its distance and its height there.
        let mut near: Option<(f64, f64)> = None;
        let mut goes_on = false;
        for (k, w) in r.points.windows(2).enumerate() {
            let ((a, ya), (b, yb)) = (w[0], w[1]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let l2 = (d[0] * d[0] + d[1] * d[1]).max(1e-9);
            let t = ((q[0] - a[0]) * d[0] + (q[1] - a[1]) * d[1]) / l2;
            let at_portal = |p: [f64; 2]| (p[0] - portal[0]).hypot(p[1] - portal[1]) < 1.0;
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
        let here = ends
            .into_iter()
            .flatten()
            .any(|(p, _)| (p[0] - portal[0]).hypot(p[1] - portal[1]) < 1.0);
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
    portal: [f64; 2],
    squares: Vec<Square>,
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
        let top = limit(self.roads.iter(), self.portal, q, false);
        self.squares_limit(q, road_y, top)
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
        self.squares_limit(q, road_y, limit(roads, self.portal, q, true))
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
    /// Lower it would lie in the tube.
    least: f64,
}

impl Point {
    /// How far it lies over the ground (m), NaN in the tube.
    fn over(&self) -> f64 {
        let y = f64::from(self.at.y);
        if y < self.least && y > self.ground {
            f64::NAN
        } else {
            y - self.ground
        }
    }
}

/// The tube's outside over the road at lateral offset `l` (m): its roof, and
/// beside it the slope.
fn over_tube(kind: SectionKind, l: f64, half: f64) -> f64 {
    let roof = |l: f64| match kind {
        SectionKind::Box => tn::BOX_ROOF_M,
        _ => tn::roof_height(l, half),
    };
    if l.abs() <= half {
        return roof(l) + DEPTH_M;
    }
    // From over the wall's edge, so that the arch's shoulder is covered.
    let beside = l.abs() - half;
    roof(half) + DEPTH_M + 0.6 - (beside - 0.6).max(0.0) / RUN
}

/// A row of the earth across the tunnel.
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
}

/// The rows behind mouth `m` of `t`, from its plane into the hill, as far as
/// the ground does not cover the tube.
fn rows(t: &PackageTunnel, m: &Mouth) -> Vec<Row> {
    let Some(x) = m.road.first() else {
        return Vec::new();
    };
    let mut out = vec![Row {
        p: [0, 1].map(|k| x.p[k] - BEHIND_M * x.dir[k]),
        road_y: x.road_y,
        dir: x.dir,
        half: x.half,
        kind: m.kind,
    }];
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
    for x in inwards {
        // (The frame may stand a little out of the roofed section.)
        let near = (m.s - x.s).abs() < FRAME_OUT_M;
        let Some(kind) = kind_at(x.s).or(near.then_some(m.kind)) else {
            break;
        };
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
    for m in t.mouths.iter().filter(|m| roofed(m.kind)) {
        over_mouth(pkg, g, pj, edge, t, m, &mut out);
    }
    out.index();
    out
}

fn over_mouth(
    pkg: &WorldPackage,
    g: &RoadGraph,
    pj: Option<&PackageJunctions>,
    edge: u32,
    t: &PackageTunnel,
    m: &Mouth,
    out: &mut Earth,
) {
    let rows = rows(t, m);
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
        return;
    };
    if rows.len() < 2 {
        return;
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
        portal,
        squares,
    };
    let n = (2.0 * REACH_M / ACROSS_M) as usize;
    // Lateral offsets, also at the tube's edges.
    let across = |r: &Row, k: usize| (-REACH_M + ACROSS_M * k as f64) * (1.0 + r.half / REACH_M);
    let mut grid: Vec<Vec<Point>> = Vec::new();
    for r in &rows {
        let row = (0..=n)
            .map(|k| {
                let l = across(r, k);
                let q = r.at(l);
                let ground = pkg.surface_height(q[0], q[1]).unwrap_or(f64::INFINITY);
                let full = r.road_y + over_tube(r.kind, l, r.half);
                let top = full.min(above.limit(q, r.road_y));
                let y = if ground.is_finite() {
                    top.max(ground - HIDDEN_M)
                } else {
                    r.road_y
                };
                Point {
                    at: Vec3::new(q[0] as f32, y as f32, q[1] as f32),
                    ground,
                    least: if l.abs() <= r.half {
                        full - DEPTH_M
                    } else {
                        f64::NEG_INFINITY
                    },
                }
            })
            .collect();
        grid.push(row);
    }
    above.keep_under(&rows, &mut grid);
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
                if over.iter().all(|o| *o < 0.02) || over.iter().any(|o| o.is_nan()) {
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
    face(pkg, first, &above, &mut out.face);
}

/// The wall that holds the earth back to the front beside the frame, on both
/// sides down to where the earth meets the ground.
fn face(pkg: &WorldPackage, r: &Row, above: &Above, out: &mut MeshArrays) {
    const STEP_M: f64 = 0.5;
    const V: f32 = 0.42;
    let out_dir = Vec3::new(r.dir[0] as f32, 0.0, r.dir[1] as f32);
    let col = |l: f64| {
        let q = r.at(l);
        let ground = pkg.surface_height(q[0], q[1])?;
        let earth = (r.road_y + over_tube(r.kind, l, r.half)).min(above.limit(q, r.road_y));
        (earth > ground + 0.02).then(|| {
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
                out.indices.extend([0, 1, 2, 1, 3, 2].map(|i| base + i));
            }
        }
    }
}

/// How much of the tube's outside lies in the open within [`BARE_REACH_M`]
/// behind mouth `m` (m²), with the ground alone and with the earth over it.
pub fn bare_m2(pkg: &WorldPackage, t: &PackageTunnel, m: &Mouth, earth: &Earth) -> [f64; 2] {
    let rows = rows(t, m);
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

#[cfg(test)]
pub(crate) mod tests;
