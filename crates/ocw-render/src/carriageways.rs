//! The carriageways of a tile, for cutting back the side dress (spec 4.8.3
//! *Road edge into the terrain*, decision 2026-12-18): a road's verge or
//! wall that would reach over another road's carriageway ends at that
//! road's edge (a path 1.3 m above a main road beside it drew its verge
//! over the main road's lanes).
//!
//! The surfaces are kept as triangles with their heights (strips as
//! quads between their edges, junction and place surfaces as their
//! meshes) in a grid of cells; [`Carriageways::reach`] walks out along a
//! verge's direction and finds where it first lies over another surface.

use std::sync::OnceLock;

use bevy::prelude::*;
use ocw_world::junction::lists::Lists;

/// Grid cell of the index (m).
const CELL_M: f32 = 4.0;
/// More cells than this: larger ones (a tile has 62 500 of them).
const CELLS_MAX: f32 = 262_144.0;
/// The walk out along a verge samples every this many metres …
const STEP_M: f32 = 0.1;
/// … and then refines the edge this many times by halving.
const REFINE: u32 = 6;
/// A verge lying less than this below another surface counts as over it
/// (it would show through or flicker there; m).
pub const CLEAR_M: f32 = 0.1;
/// The first centimetres of a verge are its own edge (a surface it starts
/// on is not one it reaches over: arms at a junction's mouth).
const START_M: f32 = 0.02;
/// … if that surface lies level with the verge's top, within this (m): a
/// junction's mouth, the same road going on. A road lying lower under the
/// verge's start – two mapped ways overlapping at different heights (4.8.6
/// Q2) – is one it reaches over: the verge ends at once and the lower
/// road shows (decision 2026-12-21: no concrete on a road surface).
pub const START_LEVEL_M: f32 = 0.2;

/// Which surface a triangle belongs to (a strip's index, then the
/// junction and place surfaces).
pub type Owner = u32;
/// The lanes in tunnels' tubes: their owners' numbers begin here.
pub const TUBES: Owner = 1 << 30;

/// The carriageways of a tile (see the module).
#[derive(Debug, Default, Clone)]
pub struct Carriageways {
    tris: Vec<([Vec3; 3], Owner)>,
    /// The triangles by cell, made at the first question after the last
    /// one was added (in two arrays: a list per cell, grown triangle by
    /// triangle, took 6 MB in a town's tile; spec 10G *Where a phone's
    /// memory goes*).
    cells: OnceLock<Cells>,
}

/// The box of the triangles in square cells.
#[derive(Debug, Clone)]
struct Cells {
    lo: Vec2,
    cell_m: f32,
    nx: usize,
    nz: usize,
    lists: Lists,
}

fn bounds(t: &[Vec3; 3]) -> (Vec2, Vec2) {
    t.iter().fold((Vec2::MAX, Vec2::MIN), |(lo, hi), p| {
        (lo.min(p.xz()), hi.max(p.xz()))
    })
}

impl Cells {
    fn of(tris: &[([Vec3; 3], Owner)]) -> Self {
        let (lo, hi) = tris
            .iter()
            .fold((Vec2::MAX, Vec2::MIN), |(lo, hi), (t, _)| {
                let (a, b) = bounds(t);
                (lo.min(a), hi.max(b))
            });
        let size = (hi - lo).max(Vec2::ZERO);
        let mut cell_m = CELL_M;
        while (size.x / cell_m + 1.0) * (size.y / cell_m + 1.0) > CELLS_MAX {
            cell_m *= 2.0;
        }
        let at = |v: f32| (v / cell_m).floor().max(0.0) as usize;
        let (nx, nz) = (at(size.x) + 1, at(size.y) + 1);
        let lists = Lists::new(nx * nz, |put| {
            for (id, (t, _)) in tris.iter().enumerate() {
                let (a, b) = bounds(t);
                let (a, b) = (a - lo, b - lo);
                for z in at(a.y)..=at(b.y) {
                    for x in at(a.x)..=at(b.x) {
                        put(z * nx + x, id as u32);
                    }
                }
            }
        });
        Self {
            lo,
            cell_m,
            nx,
            nz,
            lists,
        }
    }

    fn at(&self, p: Vec2) -> &[u32] {
        let c = ((p - self.lo) / self.cell_m).floor();
        if !(c.x >= 0.0 && c.y >= 0.0 && c.x < self.nx as f32 && c.y < self.nz as f32) {
            return &[];
        }
        self.lists.get(c.y as usize * self.nx + c.x as usize)
    }

    /// The triangles of the cells meeting the box `lo` – `hi` (some more
    /// than once).
    fn within(&self, lo: Vec2, hi: Vec2) -> Vec<u32> {
        let of = |v: f32, n: usize| ((v / self.cell_m).floor() + 1.0).clamp(0.0, n as f32) as usize;
        let (a, b) = (lo - self.lo, hi - self.lo);
        // (From the cell before the end's, which `of` counts up to.)
        let (x0, x1) = (of(a.x - self.cell_m, self.nx), of(b.x, self.nx));
        let (z0, z1) = (of(a.y - self.cell_m, self.nz), of(b.y, self.nz));
        (z0..z1)
            .flat_map(|z| (x0..x1).map(move |x| z * self.nx + x))
            .flat_map(|c| self.lists.get(c).iter().copied())
            .collect()
    }
}

impl Carriageways {
    pub fn is_empty(&self) -> bool {
        self.tris.is_empty()
    }

    /// Room for `n` more triangles, no more than that.
    pub fn reserve(&mut self, n: usize) {
        self.tris.reserve_exact(n);
    }

    /// Adds one triangle (x, surface height, z) of `owner`'s surface.
    pub fn add_triangle(&mut self, t: [Vec3; 3], owner: Owner) {
        if t.iter().all(|p| p.is_finite()) {
            self.tris.push((t, owner));
            self.cells.take();
        }
    }

    /// Adds a strip's carriageway: per point its [left, right] edge.
    pub fn add_edges(&mut self, edges: &[[Vec3; 2]], owner: Owner) {
        for w in edges.windows(2) {
            let ([l0, r0], [l1, r1]) = (w[0], w[1]);
            self.add_triangle([l0, r0, l1], owner);
            self.add_triangle([r0, r1, l1], owner);
        }
    }

    /// Adds a surface mesh (x, height, z), lifted by `lift`.
    pub fn add_mesh(
        &mut self,
        vertices: &[[f64; 3]],
        triangles: &[[u32; 3]],
        lift: f32,
        owner: Owner,
    ) {
        let v = |i: u32| {
            let q = vertices.get(i as usize).copied().unwrap_or([f64::NAN; 3]);
            Vec3::new(q[0] as f32, q[1] as f32 + lift, q[2] as f32)
        };
        for t in triangles {
            self.add_triangle(t.map(v), owner);
        }
    }

    /// Every triangle whose cells meet the box `lo` – `hi`, once.
    pub fn triangles_in(&self, lo: Vec2, hi: Vec2) -> Vec<[Vec3; 3]> {
        let cells = self.cells.get_or_init(|| Cells::of(&self.tris));
        let mut ids = cells.within(lo, hi);
        ids.sort_unstable();
        ids.dedup();
        ids.into_iter().map(|i| self.tris[i as usize].0).collect()
    }

    /// The surfaces at (x, z): their owners and heights there.
    pub fn at(&self, p: Vec2) -> impl Iterator<Item = (Owner, f32)> + '_ {
        self.cells
            .get_or_init(|| Cells::of(&self.tris))
            .at(p)
            .iter()
            .filter_map(move |&id| {
                let (t, owner) = self.tris[id as usize];
                height_in(t, p).map(|y| (owner, y))
            })
    }

    /// The first edge of a lower road out from `from` along `out`, at most
    /// `width` away: how far out (m) and its height. Surfaces `from` starts
    /// on level (a junction's arms) and those a rider passes under
    /// (`most` m or more below) are none.
    pub fn lower_edge(
        &self,
        owner: Owner,
        from: Vec3,
        out: Vec3,
        width: f32,
        most: f32,
    ) -> Option<(f32, f32)> {
        let (o, d) = (from.xz(), out.xz().normalize_or_zero());
        if self.is_empty() || d == Vec2::ZERO {
            return None;
        }
        let start: Vec<Owner> = self
            .at(o + d * START_M)
            .filter(|&(_, h)| (h - from.y).abs() <= CLEAR_M)
            .map(|(w, _)| w)
            .collect();
        let low = |t: f32| {
            self.at(o + d * t)
                .filter(|&(w, h)| {
                    w != owner && !start.contains(&w) && h < from.y - CLEAR_M && h > from.y - most
                })
                .map(|(_, h)| h)
                .max_by(f32::total_cmp)
        };
        let n = (width / STEP_M).ceil() as u32;
        let mut prev = 0.0;
        for k in 0..=n {
            let t = (START_M + k as f32 * STEP_M).min(width);
            let Some(mut h) = low(t) else {
                prev = t;
                continue;
            };
            if k == 0 {
                return Some((0.0, h));
            }
            let mut hi = t;
            for _ in 0..REFINE {
                let mid = 0.5 * (prev + hi);
                match low(mid) {
                    Some(x) => (hi, h) = (mid, x),
                    None => prev = mid,
                }
            }
            return Some((prev, h));
        }
        None
    }

    /// The lowest height `width` metres out from `from` along `out` of the
    /// surfaces `from` starts on level: a verge there lies under them.
    pub fn level_height(&self, owner: Owner, from: Vec3, out: Vec3, width: f32) -> Option<f32> {
        let (o, d) = (from.xz(), out.xz().normalize_or_zero());
        if self.is_empty() || d == Vec2::ZERO {
            return None;
        }
        let start: Vec<Owner> = self
            .at(o + d * START_M)
            .filter(|&(w, h)| w != owner && (h - from.y).abs() <= START_LEVEL_M)
            .map(|(w, _)| w)
            .collect();
        self.at(o + d * width)
            .filter(|(w, _)| start.contains(w))
            .map(|(_, h)| h)
            .reduce(f32::min)
    }

    /// How far out from `from` along `out` (horizontal, unit) a verge of
    /// `width` may reach before it lies over another surface than
    /// `owner`'s: `dress_y(t)` is the verge's height `t` metres out.
    /// Surfaces it starts on are left out (a junction's arms at its
    /// mouth; not a lane in a tunnel's tube: the open stretch beside it
    /// joins it nowhere, Tenerife 24331330), and surfaces it passes under by more than [`CLEAR_M`] (a
    /// bridge over the road, a road above a cutting). `width` where it
    /// reaches over none.
    pub fn reach(
        &self,
        owner: Owner,
        from: Vec3,
        out: Vec3,
        width: f32,
        dress_y: &dyn Fn(f32) -> f32,
    ) -> f32 {
        if self.is_empty() || width <= START_M {
            return width;
        }
        let o = from.xz();
        let d = out.xz().normalize_or_zero();
        if d == Vec2::ZERO {
            return width;
        }
        let start: Vec<Owner> = self
            .at(o + d * START_M)
            .filter(|&(w, h)| (h - from.y).abs() <= START_LEVEL_M && w < TUBES)
            .map(|(w, _)| w)
            .collect();
        let over = |t: f32| {
            let y = dress_y(t);
            self.at(o + d * t)
                .any(|(w, h)| w != owner && !start.contains(&w) && y > h - CLEAR_M)
        };
        let n = (width / STEP_M).ceil() as u32;
        let mut prev = START_M;
        for k in 1..=n {
            let t = (k as f32 * STEP_M).min(width);
            if t <= prev {
                continue;
            }
            if over(t) {
                let (mut lo, mut hi) = (prev, t);
                for _ in 0..REFINE {
                    let mid = 0.5 * (lo + hi);
                    if over(mid) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                return lo;
            }
            prev = t;
        }
        width
    }
}

/// The height of triangle `t` at (x, z) `p`, if `p` lies in it.
fn height_in(t: [Vec3; 3], p: Vec2) -> Option<f32> {
    let (a, b, c) = (t[0].xz(), t[1].xz(), t[2].xz());
    let den = (b - a).perp_dot(c - a);
    if den.abs() < 1e-9 {
        return None;
    }
    let u = (p - a).perp_dot(c - a) / den;
    let v = (b - a).perp_dot(p - a) / den;
    const E: f32 = -1e-5;
    (u >= E && v >= E && u + v <= 1.0 - E)
        .then(|| t[0].y + u * (t[1].y - t[0].y) + v * (t[2].y - t[0].y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_finds_the_triangles_of_its_cells_once() {
        let mut c = Carriageways::default();
        let all = Vec2::splat(1000.0);
        assert!(c.triangles_in(-all, all).is_empty());
        c.add_edges(&road(-3.0, 3.0, 100.0), 0);
        c.add_edges(&road(47.0, 53.0, 105.0), 1);
        assert_eq!(c.triangles_in(-all, all).len(), 40);
        let near = c.triangles_in(Vec2::new(-1000.0, 45.0), Vec2::new(1000.0, 46.0));
        assert_eq!(near.len(), 20, "the second road's cells only");
        assert!(near.iter().flatten().all(|p| p.y == 105.0));
        assert!(c.triangles_in(all, 2.0 * all).is_empty());
        assert!(c.triangles_in(-2.0 * all, -all).is_empty());
    }

    fn road(z0: f32, z1: f32, y: f32) -> Vec<[Vec3; 2]> {
        (0..=10)
            .map(|i| {
                let x = i as f32 * 10.0;
                [Vec3::new(x, y, z0), Vec3::new(x, y, z1)]
            })
            .collect()
    }

    #[test]
    fn a_verge_ends_at_the_edge_of_a_lower_road() {
        let mut c = Carriageways::default();
        c.add_edges(&road(0.0, 7.0, 100.0), 0);
        // A verge from z = 9 towards the road (−z), 3 m wide, sloping from
        // 101.3 m down to 100.5 m: over the road from z = 7.
        let dress = |t: f32| 101.3 - 0.8 * t / 3.0;
        let w = c.reach(1, Vec3::new(50.0, 101.3, 9.0), -Vec3::Z, 3.0, &dress);
        assert!((w - 2.0).abs() < 0.01, "{w}");
        // Its own road is left out; a verge far below the road (under a
        // bridge) passes.
        assert_eq!(
            c.reach(0, Vec3::new(50.0, 101.3, 9.0), -Vec3::Z, 3.0, &dress),
            3.0
        );
        let low = |_: f32| 90.0;
        assert_eq!(
            c.reach(1, Vec3::new(50.0, 90.0, 9.0), -Vec3::Z, 3.0, &low),
            3.0
        );
        // A verge starting on a road level with it (a junction's mouth)
        // passes too …
        let level = |t: f32| 100.0 - 0.8 * t / 3.0;
        assert_eq!(
            c.reach(1, Vec3::new(50.0, 100.05, 6.0), -Vec3::Z, 3.0, &level),
            3.0
        );
        // … not on a tunnel's lane in its tube: nothing joins it there
        // (Tenerife 24331330, 2026-12-28) …
        let mut tube = Carriageways::default();
        tube.add_edges(&road(0.0, 7.0, 100.0), TUBES);
        let w = tube.reach(1, Vec3::new(50.0, 100.05, 6.0), -Vec3::Z, 3.0, &level);
        assert!(w < 0.05, "{w}");
        // … but one starting over a road 1.3 m lower (two ways lying on
        // each other, 4.8.6 Q2) ends at once: no verge on that road
        // (decision 2026-12-21).
        let w = c.reach(1, Vec3::new(50.0, 101.3, 6.0), -Vec3::Z, 3.0, &dress);
        assert!(w < 0.05, "{w}");
    }
}
