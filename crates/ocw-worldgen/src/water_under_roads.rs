//! No water on a road (spec 4.8.6 *Rule: nothing obstructs the road*, stage
//! 3). The road is the height reference: where a lake's or river's level
//! (one number for a whole shore, from the terrain model) stands higher
//! than a road running through or beside it, the water gives way.
//!
//! - **Water on the grid** (lakes, wide river areas, the sea):
//!   [`lower_water_under_roads`] brings the levels of the vertices round
//!   the road down until the drawn water lies under the road's surface, as
//!   the terrain's ([`crate::clean::settle_terrain_under_surfaces`]): never
//!   lower than the road asks for, so a causeway or a bank road stands out
//!   of the water and the next cell is level again. Where the level would
//!   go below its own bed, the water ends before the road.
//! - **Rivers and streams along their course** (section `WATR`):
//!   [`cut_streams_at_roads`] ends the ribbon at the road's edge and lets it
//!   go on behind it (a culvert), or keeps it as wide as the room beside a
//!   road along its bank. A stream passing under a bridge stays whole.
//!
//! Both take the road surfaces as drawn, as points
//! (`ocw_render::road_rules::drawn`). Pure.

use std::collections::{HashMap, HashSet};

use ocw_world::package::WorldPackage;
use ocw_world::water_lines::WaterLine;

use crate::clean::{Under, holders, lowered_under};
use crate::landuse::WATER_DEPTH_M;

/// The water lies this far under a road's surface (m; as the terrain).
pub const UNDER_M: f64 = 0.05;
/// A stream's drawn water keeps this far from a road's edge (m).
pub const BESIDE_M: f64 = 0.4;
/// Water this far over a road, or higher, passes over it (m; the clear
/// profile's highest headroom).
const OVER_M: f64 = 4.5;
/// The client drapes a ribbon this far over the ground
/// (`ocw_render::water::RIBBON_LIFT_M`).
pub const DRAPE_M: f64 = 0.08;
/// The ribbons are looked at this often along and across (m).
const LOOK_M: f64 = 0.5;
/// A ribbon beside a road stays if at least this share of its half width
/// and [`NARROW_MIN_M`] are left.
const NARROW_SHARE: f64 = 0.4;
const NARROW_MIN_M: f64 = 1.0;
/// Grid of the road points (m).
const CELL_M: f64 = 0.5;

fn water_level(pkg: &WorldPackage, gi: i64, gk: i64) -> Option<f64> {
    let step = i64::from(pkg.samples) - 1;
    let tiles = &pkg.landuse.as_ref()?.tiles;
    holders(gi, gk, step)
        .find_map(|(key, at)| tiles.get(&key)?.water_level(at as u32))
        .map(f64::from)
}

/// Whether the grid's water would show at a road point (x, road height, z).
pub fn grid_water_over(pkg: &WorldPackage, p: [f64; 3]) -> bool {
    let max = p[1] - UNDER_M;
    Under::at(p[0], p[2], pkg.spacing_m(), max, &|i, k| {
        water_level(pkg, i, k)
    })
    .is_some()
}

/// What [`lower_water_under_roads`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LevelStats {
    /// Road points the water stood over.
    pub violations: usize,
    /// Levels brought down, and by how much at most (m).
    pub lowered: usize,
    pub max_lowered_m: f64,
    /// Vertices the water was taken from: x, z, and how far its level stood
    /// over what the road there allows (m); the worst first.
    pub left_out: Vec<([f64; 2], f64)>,
}

/// Lowers the grid's water levels under the road points `roads` (x, road
/// height, z). A level that would have to go below its own bed
/// ([`WATER_DEPTH_M`] under it) is not the water's there: a pond on a slope
/// has one level, metres over a path at its foot, and bent down to the path
/// it was a sheet standing on edge (Liechtenstein, 2026-12-26: 12 m within
/// one cell). The water ends a cell before the road instead.
pub fn lower_water_under_roads(pkg: &mut WorldPackage, roads: &[[f64; 3]]) -> LevelStats {
    let sp = pkg.spacing_m();
    let step = i64::from(pkg.samples) - 1;
    let shared: &WorldPackage = pkg;
    let mut stats = LevelStats::default();
    let mut gone: HashMap<Cell, f64> = HashMap::new();
    let moved = loop {
        let level = |i, k| {
            (!gone.contains_key(&(i, k)))
                .then(|| water_level(shared, i, k))
                .flatten()
        };
        let cons: Vec<Under> = roads
            .iter()
            .filter_map(|p| Under::at(p[0], p[2], sp, p[1] - UNDER_M, &level))
            .collect();
        stats.violations = stats.violations.max(cons.len());
        let moved = lowered_under(&cons, &level);
        let deep: Vec<_> = (moved.iter())
            .filter(|(_, old, new)| old - new > WATER_DEPTH_M)
            .map(|(v, old, new)| (*v, old - new))
            .collect();
        if deep.is_empty() {
            break moved;
        }
        gone.extend(deep);
    };
    let mut set = |(gi, gk): Cell, to: Option<f64>| {
        let Some(lu) = pkg.landuse.as_mut() else {
            return;
        };
        // Every tile that holds the vertex (tiles hold both borders).
        for (key, at) in holders(gi, gk, step) {
            let idx = at as u32;
            if let Some(t) = lu.tiles.get_mut(&key)
                && let Ok(at) = t.water.binary_search_by_key(&idx, |w| w.0)
            {
                match to {
                    Some(l) => t.water[at].1 = l as f32,
                    None => drop(t.water.remove(at)),
                }
            }
        }
    };
    for (v, old, new) in moved {
        stats.lowered += 1;
        stats.max_lowered_m = stats.max_lowered_m.max(old - new);
        set(v, Some(new));
    }
    for (v, over) in gone {
        stats
            .left_out
            .push(([v.0 as f64 * sp, v.1 as f64 * sp], over));
        set(v, None);
    }
    (stats.left_out).sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then(a.0[0].total_cmp(&b.0[0]))
            .then(a.0[1].total_cmp(&b.0[1]))
    });
    stats
}

type Cell = (i64, i64);

fn cell(x: f64, z: f64) -> Cell {
    ((x / CELL_M).floor() as i64, (z / CELL_M).floor() as i64)
}

/// The grid cells a package's ribbons cover: only road points there matter
/// to [`cut_streams_at_roads`].
pub struct StreamCells(HashSet<Cell>);

impl StreamCells {
    pub fn new(pkg: &WorldPackage) -> Self {
        let mut out = HashSet::new();
        for l in lines(pkg) {
            for s in sections(&l.points, &|_, _| None) {
                for (x, z, _) in s.across() {
                    let c = cell(x, z);
                    out.extend((-1..=1).flat_map(|i| (-1..=1).map(move |k| (c.0 + i, c.1 + k))));
                }
            }
        }
        Self(out)
    }

    pub fn holds(&self, p: [f64; 3]) -> bool {
        self.0.contains(&cell(p[0], p[2]))
    }
}

fn lines(pkg: &WorldPackage) -> impl Iterator<Item = &WaterLine> {
    (pkg.look.water_lines.iter()).flat_map(|w| w.tiles.values().flatten())
}

/// One look across a ribbon.
struct Section {
    /// The stored values there (x, level, z, width).
    at: [f64; 4],
    /// The drawn water's left, middle and right.
    row: [[f64; 3]; 3],
    /// The point's index if it is one of the line's own.
    own: bool,
}

impl Section {
    /// Points across, with their height and distance from the middle.
    fn across_with(&self) -> impl Iterator<Item = (f64, f64, f64, f64)> + '_ {
        let half = self.at[3] / 2.0;
        let n = (half / LOOK_M).ceil().max(1.0) as i32;
        (-n..=n).map(move |i| {
            let t = f64::from(i) / f64::from(n);
            let (m, e) = (self.row[1], self.row[if i < 0 { 0 } else { 2 }]);
            let q: [f64; 3] = std::array::from_fn(|c| m[c] + (e[c] - m[c]) * t.abs());
            (q[0], q[1], q[2], half * t.abs())
        })
    }

    fn across(&self) -> impl Iterator<Item = (f64, f64, f64)> + '_ {
        self.across_with().map(|(x, y, z, _)| (x, z, y))
    }
}

/// The looks along a ribbon's points, on the quads the client draws
/// (`ocw_render::water::ribbon_arrays`: rows at the points, draped over
/// `ground`).
fn sections(points: &[[f32; 4]], ground: &dyn Fn(f64, f64) -> Option<f64>) -> Vec<Section> {
    let n = points.len();
    let row = |j: usize| -> [[f64; 3]; 3] {
        let p = points[j].map(f64::from);
        let (a, b) = (points[j.saturating_sub(1)], points[(j + 1).min(n - 1)]);
        let d = [f64::from(b[0] - a[0]), f64::from(b[2] - a[2])];
        let len = d[0].hypot(d[1]).max(1e-6);
        [-1.0, 0.0, 1.0].map(|s| {
            let half = p[3] / 2.0 * s;
            let (x, z) = (p[0] - d[1] / len * half, p[2] + d[0] / len * half);
            [x, ground(x, z).map_or(p[1], |g| p[1].max(g + DRAPE_M)), z]
        })
    };
    let mut out = Vec::new();
    for j in 0..n.saturating_sub(1) {
        let (a, b) = (points[j].map(f64::from), points[j + 1].map(f64::from));
        let (ra, rb) = (row(j), row(j + 1));
        let steps = ((b[0] - a[0]).hypot(b[2] - a[2]) / LOOK_M).ceil().max(1.0) as usize;
        let last = usize::from(j + 2 == n);
        for i in 0..steps + last {
            let t = i as f64 / steps as f64;
            out.push(Section {
                at: std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t),
                row: std::array::from_fn(|s| {
                    std::array::from_fn(|c| ra[s][c] + (rb[s][c] - ra[s][c]) * t)
                }),
                own: i == 0 || i == steps,
            });
        }
    }
    out
}

/// What [`cut_streams_at_roads`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StreamStats {
    /// Gaps cut under roads, their length (m).
    pub cuts: usize,
    pub cut_m: f64,
    /// Length narrowed beside a road (m).
    pub narrowed_m: f64,
}

/// Cuts the ribbons of `pkg` at the road points `roads` (x, road height, z)
/// they would be drawn on.
pub fn cut_streams_at_roads(pkg: &mut WorldPackage, roads: &[[f64; 3]]) -> StreamStats {
    let mut st = StreamStats::default();
    let mut at: HashMap<Cell, Vec<f64>> = HashMap::new();
    for p in roads {
        let l = at.entry(cell(p[0], p[2])).or_default();
        // One per height (roads over each other).
        if l.iter().all(|h| (h - p[1]).abs() > 0.02) {
            l.push(p[1]);
        }
    }
    if at.is_empty() {
        return st;
    }
    let Some(mut water) = pkg.look.water_lines.take() else {
        return st;
    };
    let ground = |x: f64, z: f64| pkg.surface_height(x, z);
    // A ribbon that ends elsewhere is draped anew there: looked at again.
    const ROUNDS: usize = 8;
    // Whether water at height `y` covers a road at (x, z).
    // (or lies next to one: a cell a road only touches holds no point of it).
    let covers = |x: f64, y: f64, z: f64| {
        const NEXT_M: f64 = 0.25;
        [(0.0, 0.0), (1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)]
            .iter()
            .any(|(i, k)| {
                at.get(&cell(x + i * NEXT_M, z + k * NEXT_M))
                    .is_some_and(|l| l.iter().any(|h| (0.0..OVER_M).contains(&(y - h))))
            })
    };
    for lines in water.tiles.values_mut() {
        for _ in 0..ROUNDS {
            let before = (st.cuts, st.narrowed_m);
            *lines = std::mem::take(lines)
                .into_iter()
                .flat_map(|l| cut_line(l, &ground, &covers, &mut st))
                .collect();
            if (st.cuts, st.narrowed_m) == before {
                break;
            }
        }
    }
    water.tiles.retain(|_, l| !l.is_empty());
    pkg.look.water_lines = (!water.tiles.is_empty()).then_some(water);
    st
}

/// The pieces of `l` beside the roads `covers` knows.
fn cut_line(
    l: WaterLine,
    ground: &dyn Fn(f64, f64) -> Option<f64>,
    covers: &dyn Fn(f64, f64, f64) -> bool,
    st: &mut StreamStats,
) -> Vec<WaterLine> {
    let looks = sections(&l.points, ground);
    // The half width free of roads at each look: as drawn between the
    // rows, and as it would lie on the ground there.
    let free: Vec<f64> = looks
        .iter()
        .map(|s| {
            s.across_with()
                .filter(|&(x, y, z, _)| {
                    let on = ground(x, z).map_or(y, |g| y.max(g + DRAPE_M));
                    covers(x, y, z) || covers(x, on, z)
                })
                .map(|q| q.3)
                .fold(f64::INFINITY, f64::min)
        })
        .collect();
    if free.iter().all(|f| f.is_infinite()) {
        return vec![l];
    }
    // The half width kept (0: cut), with the room of the looks beside it.
    let half: Vec<f64> = (0..looks.len())
        .map(|i| {
            let whole = looks[i].at[3] / 2.0;
            let room = free[i.saturating_sub(1)..(i + 2).min(free.len())]
                .iter()
                .fold(f64::INFINITY, |a, b| a.min(*b))
                - BESIDE_M;
            if room >= whole {
                whole
            } else if room >= (NARROW_SHARE * whole).max(NARROW_MIN_M) {
                room
            } else {
                0.0
            }
        })
        .collect();
    let mut out: Vec<WaterLine> = Vec::new();
    let mut run: Vec<[f32; 4]> = Vec::new();
    let mut flush = |run: &mut Vec<[f32; 4]>| {
        let points = std::mem::take(run);
        if points.len() >= 2 {
            out.push(WaterLine {
                width_m: l.width_m,
                points,
            });
        }
    };
    for (i, s) in looks.iter().enumerate() {
        let len = looks
            .get(i + 1)
            .map_or(0.0, |n| (n.at[0] - s.at[0]).hypot(n.at[2] - s.at[2]));
        if half[i] == 0.0 {
            st.cuts += usize::from(i == 0 || half[i - 1] > 0.0);
            st.cut_m += len;
            flush(&mut run);
            continue;
        }
        let whole = |k: usize| half[k] >= looks[k].at[3] / 2.0;
        if !whole(i) {
            st.narrowed_m += len;
        }
        // The line's own points, and those round a change.
        let near = i.saturating_sub(1)..(i + 2).min(looks.len());
        if s.own || near.into_iter().any(|k| !whole(k)) {
            run.push([
                s.at[0] as f32,
                s.at[1] as f32,
                s.at[2] as f32,
                (2.0 * half[i]) as f32,
            ]);
        }
    }
    flush(&mut run);
    out
}

#[cfg(test)]
mod tests;
