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
//!   go below its own bed, the water ends before the road, behind a bank
//!   ([`bank_beside_roads`]): the shore runs along the road, not along the
//!   grid's cells.
//! - **Rivers and streams along their course** (section `WATR`):
//!   [`cut_streams_at_roads`] ends the ribbon at the road's edge and lets it
//!   go on behind it (a culvert), or keeps it as wide as the room beside a
//!   road along its bank. A stream passing under a bridge stays whole.
//!
//! Both take the road surfaces as drawn, as points
//! (`ocw_render::road_rules::drawn`). Pure.

use std::collections::{HashMap, HashSet};

use ocw_world::landuse::LandClass;
use ocw_world::package::{TileKey, WorldPackage};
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

/// A grid vertex the water was taken from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LeftOut {
    /// The vertex, and its place (x, z).
    pub vertex: (i64, i64),
    pub at: [f64; 2],
    /// The level it had, and how far that stood over what the road there
    /// allows (m).
    pub level_m: f64,
    pub over_m: f64,
}

/// What [`lower_water_under_roads`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LevelStats {
    /// Road points the water stood over.
    pub violations: usize,
    /// Levels brought down, and by how much at most (m).
    pub lowered: usize,
    pub max_lowered_m: f64,
    /// Vertices the water was taken from, the worst first.
    pub left_out: Vec<LeftOut>,
    /// Small waters brought down as a whole.
    pub ponds: usize,
}

/// Lowers the grid's water levels under the road points `roads` (x, road
/// height, z). A level that would have to go below its own bed
/// ([`WATER_DEPTH_M`] under it) is not the water's there: a pond on a slope
/// has one level, metres over a path at its foot, and bent down to the path
/// it was a sheet standing on edge (Liechtenstein, 2026-12-26: 12 m within
/// one cell). A small water comes down as a whole as far as that keeps most of
/// it ([`lower_ponds`], `mem`, `beside` as in [`close_shores`]); what is left
/// too high ends a cell before the road instead.
pub fn lower_water_under_roads(
    pkg: &mut WorldPackage,
    roads: &[[f64; 3]],
    mem: &mut Shores,
    beside: RoadsBeside,
) -> LevelStats {
    mem.note_beds(pkg);
    let ponds = lower_ponds_over(pkg, roads, mem, beside);
    LevelStats {
        ponds,
        ..levels_under_roads(pkg, roads)
    }
}

/// [`lower_ponds`] for the waters that show over the road points `roads`.
fn lower_ponds_over(
    pkg: &mut WorldPackage,
    roads: &[[f64; 3]],
    mem: &mut Shores,
    beside: RoadsBeside,
) -> usize {
    let mut out = 0;
    for _ in 0..POND_LOOKS {
        let level = |i, k| water_level(pkg, i, k);
        let cons: Vec<Under> = (roads.iter())
            .filter_map(|p| Under::at(p[0], p[2], pkg.spacing_m(), p[1] - UNDER_M, &level))
            .collect();
        let high: Vec<(Cell, f64)> = (lowered_under(&cons, &level).iter())
            .map(|(v, old, new)| (*v, old - new))
            .collect();
        let n = lower_ponds(pkg, &high, mem, beside, false);
        if n == 0 {
            break;
        }
        out += n;
    }
    out
}

fn levels_under_roads(pkg: &mut WorldPackage, roads: &[[f64; 3]]) -> LevelStats {
    let sp = pkg.spacing_m();
    let step = i64::from(pkg.samples) - 1;
    let shared: &WorldPackage = pkg;
    let mut stats = LevelStats::default();
    let mut gone: HashMap<Cell, (f64, f64)> = HashMap::new();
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
            .map(|(v, old, new)| (*v, (*old, old - new)))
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
    for (v, (level_m, over_m)) in gone {
        stats.left_out.push(LeftOut {
            vertex: v,
            at: [v.0 as f64 * sp, v.1 as f64 * sp],
            level_m,
            over_m,
        });
        set(v, None);
    }
    (stats.left_out).sort_by(|a, b| b.over_m.total_cmp(&a.over_m).then(a.vertex.cmp(&b.vertex)));
    stats
}

/// The bank between a road and water that stands too high beside it rises
/// over the water by this much per metre from the shore …
const BANK_SLOPE: f64 = 0.12;
/// … and the road keeps the cells it lies in: the bank's crest begins a
/// cell's diagonal from its surface (in grid steps), the shore lies another
/// one behind it, so that every cell the shore crosses has the bank's
/// heights at all four corners and the shore runs along the road.
const CREST_CELLS: f64 = 1.45;
/// The bank is shaped this far from the vertices the water was taken from
/// (grid steps).
const BANK_REACH: i64 = 6;

/// How far from the water taken away the roads count for the bank (m).
pub fn bank_reach_m(pkg: &WorldPackage) -> f64 {
    (BANK_REACH as f64 + 2.0 * CREST_CELLS) * pkg.spacing_m()
}

/// What [`bank_beside_roads`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BankStats {
    /// Ground raised to a bank (vertices), and by how much at most (m).
    pub raised: usize,
    pub max_raised_m: f64,
    /// More vertices the water was taken from: between the bank and the
    /// road.
    pub dry: usize,
    /// Cells coloured as water that have none, now as the ground beside.
    pub recoloured: usize,
}

/// Gives the water that ends before a road (`gone`,
/// [`LevelStats::left_out`]) a bank: taken away vertex by vertex it ended in
/// steps of a whole grid cell, a sheet standing in the air over the road's
/// ground, which stayed coloured as water (Liechtenstein, 2026-12-26). Here
/// the ground rises from the road to a bank a little over the water and
/// falls into it by the distance from the road, so the shore is a smooth
/// line beside it. `roads`: the drawn road surfaces near (x, road height,
/// z), some metres apart at most ([`bank_reach_m`]); those higher than the
/// water are no limit to it.
pub fn bank_beside_roads(
    pkg: &mut WorldPackage,
    gone: &[LeftOut],
    roads: &[[f64; 3]],
) -> BankStats {
    let mut st = BankStats::default();
    let sp = pkg.spacing_m();
    let step = i64::from(pkg.samples) - 1;
    let crest = CREST_CELLS * sp;
    let shore = 2.0 * crest;
    // The vertices round those without water, each with its water's level.
    let mut near: HashMap<Cell, f64> = HashMap::new();
    let lost: HashMap<Cell, f64> = gone.iter().map(|g| (g.vertex, g.level_m)).collect();
    for g in gone {
        for i in -BANK_REACH..=BANK_REACH {
            for k in -BANK_REACH..=BANK_REACH {
                let v = (g.vertex.0 + i, g.vertex.1 + k);
                if near.contains_key(&v) {
                    continue;
                }
                if let Some(l) = lost.get(&v).copied().or_else(|| water_level(pkg, v.0, v.1)) {
                    near.insert(v, l);
                }
            }
        }
    }
    // The road points by cells of the shore's distance.
    let bucket = |x: f64, z: f64| ((x / shore).floor() as i64, (z / shore).floor() as i64);
    let mut at: HashMap<Cell, Vec<[f64; 3]>> = HashMap::new();
    for p in roads {
        at.entry(bucket(p[0], p[2])).or_default().push(*p);
    }
    let mut verts: Vec<(Cell, f64)> = near.into_iter().collect();
    verts.sort_by_key(|v| v.0);
    let mut changed: HashSet<Cell> = lost.keys().copied().collect();
    for &(v, level) in &verts {
        let q = [v.0 as f64 * sp, v.1 as f64 * sp];
        let b = bucket(q[0], q[1]);
        let far = (-2..=2)
            .flat_map(|i| (-2..=2).map(move |k| (b.0 + i, b.1 + k)))
            .filter_map(|c| at.get(&c))
            .flatten()
            .filter(|p| p[1] - UNDER_M < level)
            .map(|p| (p[0] - q[0]).hypot(p[2] - q[1]))
            .fold(f64::INFINITY, f64::min);
        let was_lost = lost.contains_key(&v);
        if far < crest {
            if !was_lost {
                st.dry += 1;
                changed.insert(v);
                set_level(pkg, v, step, None);
            }
            continue;
        }
        if was_lost {
            // (Its cell no longer touches the road: it is the bank's.)
            set_level(pkg, v, step, Some(level as f32));
        }
        let to = level + BANK_SLOPE * (shore - far);
        let Some(h) = ground(pkg, v, step) else {
            continue;
        };
        // (No mound: where more is missing the water dries up, as at any
        // shore, [`close_shores`]; a tank in Tenerife got a bank of 12.8 m.)
        if to > h && to - h <= SHORE_MAX_M && far < shore + 2.0 * crest {
            st.raised += 1;
            st.max_raised_m = st.max_raised_m.max(to - h);
            changed.insert(v);
            crate::clean::set_vertex(pkg, v.0, v.1, to as f32);
        }
    }
    st.recoloured = recolour_dry(pkg, &changed);
    st
}

/// A shore may be raised by this much at most (m): what needs more is no
/// shore but a sheet over a slope, and dries up.
const SHORE_MAX_M: f64 = 3.0;
/// A water of at least this many grid points (1 ha of a 5 m grid: a river, a
/// lake) does not dry up from its edge inwards: its shore may be raised by
/// [`BIG_SHORE_MAX_M`], and a house over it takes nothing away
/// (Liechtenstein, 2026-12-27: under the roof of the Alte Rheinbrücke in
/// Vaduz 244 points of the Rhine went dry one after the other).
const BIG_WATER: usize = 400;
const BIG_SHORE_MAX_M: f64 = 8.0;
/// Beside a house the ground is raised by this much at most (m).
const HOUSE_MAX_M: f64 = 0.5;
/// Water that ends this far over the ground is a shore (m): beside a path as
/// high as the water no ground can rise over it (Liechtenstein, 2026-12-28,
/// -2892, 1908: 775 m² of a pond had dried up for 2 - 20 cm at its edge).
const FLOAT_M: f64 = 0.15;
/// Ground up to this far over the water inside its area is a bed that was
/// filled up (m).
const FILLED_M: f64 = 0.3;
/// ([`BED_UNDER_M`] of water may be dug this near to a road: its verge
/// reaches down that far.)
const BED_BESIDE_M: f64 = 2.5;
/// The ground at a shore lies at least this far over the water (m) …
const SHORE_OVER_M: f64 = 0.05;
/// … and by this much per share of land round it more or less, so that the
/// line where water and ground meet runs smoothly through the grid's cells.
const SHORE_SHAPE_M: f64 = 1.5;
/// The share of water round a vertex (weighted, two vertices far) at which
/// the ground meets the water: on a straight shore half way between the last
/// vertex with water (0.69) and the first without (0.31).
const SHORE_SHARE: f64 = 0.5;
/// The bed beside a shore is raised no nearer to the water than this (m): a
/// small pond keeps its water.
const BED_UNDER_M: f64 = 0.25;
/// How often the shores are looked at again at most: drying up one vertex
/// makes its neighbour the shore.
const SHORE_ROUNDS: usize = 24;

/// A small water that stands too high somewhere at its edge comes down by
/// this much at most (m) …
const FALL_M: f64 = 3.0;
/// … if it is no longer than this (m): a canal has no one level that fits
/// both its ends.
const LONG_M: f64 = 150.0;
/// The water of a grid point lost at the edge weighs as much as bringing this
/// many down by a metre: a corner over a path is no reason to sink a whole
/// reservoir.
const LOST_WEIGHT: f64 = 30.0;
/// A long or big water comes down by this much at most (m), and only near the
/// place that needs it: by this much less each metre farther off. Its bed
/// there is at least so deep.
const DIP_M: f64 = 0.6;
const DIP_SLOPE: f64 = 0.01;
const DIP_BED_M: f64 = 0.6;
/// Its bed is dug no steeper than this from a road's edge down (m per m), and
/// from this far under it.
const DIG_SLOPE: f64 = 0.6;
const DIG_UNDER_M: f64 = 0.3;
/// How often a look brings the same waters down again at most.
const POND_LOOKS: usize = 8;

/// What the looks at a world's shores remember.
#[derive(Debug, Clone, Default)]
pub struct Shores {
    /// The vertices raised by an earlier look; one that a road or a step
    /// after it brought down again dries up, so the looks come to an end.
    tried: HashSet<Cell>,
    /// The vertices a shore was raised at outside the water: they are no bed
    /// of it, and no shore lies outside them again.
    round: HashSet<Cell>,
    /// By how much the water at a vertex was brought down (m).
    fallen: HashMap<Cell, f64>,
    /// The vertices with water before the first look: where none is left in
    /// the end, its bed is filled up ([`fill_dried`]).
    beds: Option<HashSet<Cell>>,
}

impl Shores {
    fn note_beds(&mut self, pkg: &WorldPackage) {
        if self.beds.is_some() {
            return;
        }
        let step = i64::from(pkg.samples) - 1;
        let beds = (pkg.landuse.iter().flat_map(|lu| &lu.tiles))
            .flat_map(|(key, t)| {
                // (The sea keeps its bed.)
                t.water.iter().filter(|w| w.1 > 0.0).map(move |w| {
                    let at = i64::from(w.0);
                    (
                        i64::from(key.x) * step + at % (step + 1),
                        i64::from(key.z) * step + at / (step + 1),
                    )
                })
            })
            .collect();
        self.beds = Some(beds);
    }
}

/// Brings the small waters down that stand too high at the vertices `high`
/// (with how much, m): one level fits a tank mapped on a slope, or a pond a
/// path runs round, only if it lies under the path and its low bank. Taken
/// away at the edge instead, vertex by vertex, one water in six of Tenerife's
/// was gone (2026-12-28). By how much weighs the points lost at the edge
/// against the whole water sunk. The bed is dug as deep again, but not in
/// under a road or a house. Returns how many waters.
fn lower_ponds(
    pkg: &mut WorldPackage,
    high: &[(Cell, f64)],
    mem: &mut Shores,
    beside: RoadsBeside,
    dips: bool,
) -> usize {
    let sp = pkg.spacing_m();
    let step = i64::from(pkg.samples) - 1;
    let by: HashMap<Cell, f64> = high.iter().copied().collect();
    let mut seen: HashSet<Cell> = HashSet::new();
    // (Each water's points with how far they come down.)
    let mut fall: Vec<Vec<(Cell, f64)>> = Vec::new();
    let mut first: Vec<Cell> = by.keys().copied().collect();
    first.sort_unstable();
    for v in first {
        if seen.contains(&v) || water_level(pkg, v.0, v.1).is_none_or(|l| l <= 0.0) {
            continue;
        }
        let mut body = vec![v];
        seen.insert(v);
        let mut at = 0;
        while at < body.len() {
            let v = body[at];
            at += 1;
            for d in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let c = (v.0 + d.0, v.1 + d.1);
                if water_level(pkg, c.0, c.1).is_some_and(|l| l > 0.0) && seen.insert(c) {
                    body.push(c);
                }
            }
        }
        let long = |of: fn(&Cell) -> i64| {
            let (lo, hi) = (body.iter().map(of).min(), body.iter().map(of).max());
            (hi.unwrap_or(0) - lo.unwrap_or(0)) as f64 * sp
        };
        if body.len() >= BIG_WATER || long(|c| c.0).hypot(long(|c| c.1)) > LONG_M {
            if dips {
                let d = dip(pkg, &body, &by, mem);
                if !d.is_empty() {
                    fall.push(d);
                }
            }
            continue;
        }
        let had = (body.iter())
            .filter_map(|c| mem.fallen.get(c))
            .fold(0.0f64, |a, b| a.max(*b));
        let needs: Vec<f64> = body.iter().filter_map(|c| by.get(c)).copied().collect();
        let cost = |d: f64| {
            let lost = needs.iter().filter(|n| **n > d + 1e-6).count();
            LOST_WEIGHT * lost as f64 + d * body.len() as f64
        };
        let best = (needs.iter().copied())
            .filter(|d| *d > 0.0 && d + had <= FALL_M)
            .min_by(|a, b| cost(*a).total_cmp(&cost(*b)).then(a.total_cmp(b)));
        if let Some(d) = best.filter(|d| cost(*d) < cost(0.0)) {
            // (Heights are kept as f32.)
            let d = d + 0.005;
            mem.fallen.extend(body.iter().map(|c| (*c, had + d)));
            fall.push(body.into_iter().map(|c| (c, d)).collect());
        }
    }
    if fall.is_empty() {
        return 0;
    }
    let places: Vec<LeftOut> = (fall.iter().flatten())
        .map(|(v, _)| left_at(*v, sp))
        .collect();
    let reach = CREST_CELLS * sp;
    let near = Near::new(beside(pkg, &places), reach);
    let houses = houses(pkg);
    // (A point so near a road carries it.)
    let cell_m = sp * std::f64::consts::SQRT_2;
    for body in &fall {
        for &(v, d) in body {
            let Some(l) = water_level(pkg, v.0, v.1).map(|l| l - d) else {
                continue;
            };
            set_level(pkg, v, step, Some(l as f32));
            let Some(h) = ground(pkg, v, step) else {
                continue;
            };
            let least = (near.of([v.0 as f64 * sp, v.1 as f64 * sp]))
                .map(|(p, off)| p[1] - DIG_UNDER_M - DIG_SLOPE * (off - cell_m).max(0.0))
                .fold(l - BED_UNDER_M, f64::max);
            if least < h && !houses.contains(&v) && !mem.round.contains(&v) {
                crate::clean::set_vertex(pkg, v.0, v.1, least as f32);
            }
        }
    }
    fall.len()
}

/// How far each point of the long or big water `body` comes down for the
/// `needs` of its points beside a road a little lower: there by so much, less
/// by [`DIP_SLOPE`] from there on. A shore could not rise over the road, and
/// cell after cell of a river a metre deep dried up for some centimetres
/// (Andorra, the Valira, 2026-12-28, -6542, 4162: 1,750 of 2,200 m²).
fn dip(
    pkg: &WorldPackage,
    body: &[Cell],
    needs: &HashMap<Cell, f64>,
    mem: &mut Shores,
) -> Vec<(Cell, f64)> {
    let sp = pkg.spacing_m();
    let step = i64::from(pkg.samples) - 1;
    let had = |c: &Cell| mem.fallen.get(c).copied().unwrap_or(0.0);
    let mut by: HashMap<Cell, f64> = HashMap::new();
    let mut open: Vec<Cell> = Vec::new();
    for c in body {
        // (Not for the water that has run over its bank: that dries up.)
        let depth = |c: &Cell| Some(water_level(pkg, c.0, c.1)? - ground(pkg, *c, step)?);
        let need = needs.get(c).copied().unwrap_or(0.0);
        let bed = need > 0.0 && depth(c).is_some_and(|d| d > DIP_BED_M);
        if bed && need + had(c) <= DIP_M {
            by.insert(*c, need + 0.005);
            open.push(*c);
        }
    }
    let of: HashSet<Cell> = body.iter().copied().collect();
    let mut at = 0;
    while at < open.len() {
        let v = open[at];
        at += 1;
        let d = by[&v] - DIP_SLOPE * sp;
        if d <= 0.0 {
            continue;
        }
        for (i, k) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let c = (v.0 + i, v.1 + k);
            if of.contains(&c) && by.get(&c).is_none_or(|b| d > b + 1e-9) {
                by.insert(c, d);
                open.push(c);
            }
        }
    }
    let mut out: Vec<(Cell, f64)> = by.into_iter().collect();
    out.sort_by_key(|x| x.0);
    for (c, d) in &out {
        *mem.fallen.entry(*c).or_default() += d;
    }
    out
}

fn left_at(v: Cell, sp: f64) -> LeftOut {
    LeftOut {
        vertex: v,
        at: [v.0 as f64 * sp, v.1 as f64 * sp],
        level_m: 0.0,
        over_m: 0.0,
    }
}

/// Road points by cells of the distance they count within.
struct Near {
    reach: f64,
    at: HashMap<Cell, Vec<[f64; 3]>>,
}

impl Near {
    fn new(points: Vec<[f64; 3]>, reach: f64) -> Self {
        let mut out = Self {
            reach,
            at: HashMap::new(),
        };
        for p in points {
            let c = out.cell([p[0], p[2]]);
            out.at.entry(c).or_default().push(p);
        }
        out
    }

    fn cell(&self, q: [f64; 2]) -> Cell {
        let c = q.map(|a| (a / self.reach).floor() as i64);
        (c[0], c[1])
    }

    /// The points within the reach of `q`, each with how far off (m).
    fn of(&self, q: [f64; 2]) -> impl Iterator<Item = ([f64; 3], f64)> + '_ {
        let b = self.cell(q);
        (-1..=1)
            .flat_map(move |i| (-1..=1).map(move |k| (b.0 + i, b.1 + k)))
            .filter_map(|c| self.at.get(&c))
            .flatten()
            .map(move |p| (*p, (p[0] - q[0]).hypot(p[2] - q[1])))
            .filter(|x| x.1 < self.reach)
    }
}

/// The vertices in a building's outline or a cell beside it: not all of the
/// box round a house askew to the grid.
fn houses(pkg: &WorldPackage) -> HashSet<Cell> {
    let sp = pkg.spacing_m();
    let v_of = |v: f64| (v / sp).floor() as i64;
    let mut out = HashSet::new();
    for b in pkg.buildings.iter().flat_map(|b| b.values()).flatten() {
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for p in &b.outline {
            for a in 0..2 {
                lo[a] = lo[a].min(f64::from(p[a]));
                hi[a] = hi[a].max(f64::from(p[a]));
            }
        }
        if lo[0] <= hi[0] {
            let near = |c: &Cell| {
                (-1..=1).any(|i| {
                    (-1..=1).any(|k| {
                        let p = [(c.0 + i) as f64 * sp, (c.1 + k) as f64 * sp].map(|a| a as f32);
                        ocw_world::ortho::point_in_ring(p, &b.outline)
                    })
                })
            };
            out.extend(
                (v_of(lo[0]) - 1..=v_of(hi[0]) + 2)
                    .flat_map(|i| (v_of(lo[1]) - 1..=v_of(hi[1]) + 2).map(move |k| (i, k)))
                    .filter(near),
            );
        }
    }
    out
}

/// What [`close_shores`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShoreStats {
    /// Vertices where the water ended in the air at the first look, and
    /// after the last.
    pub floating: usize,
    pub left: usize,
    /// Vertices whose bed was dug out again ([`filled_beds`]).
    pub deepened: usize,
    /// Small waters brought down as a whole ([`lower_ponds`]).
    pub ponds: usize,
    /// Ground raised to a shore (vertices), and by how much at most (m).
    pub raised: usize,
    pub max_raised_m: f64,
    /// Vertices the water was taken from: x, z, level, and how far that
    /// stood over the ground (m).
    pub dry: Vec<[f64; 4]>,
    /// Cells coloured as water that have none, now as the ground beside.
    pub recoloured: usize,
}

/// The drawn road points (x, road height, z) round the given vertices.
pub type RoadsBeside<'a> = &'a dyn Fn(&WorldPackage, &[LeftOut]) -> Vec<[f64; 3]>;

/// The vertices where `pkg`'s lakes and rivers end in the air: the client
/// draws a cell's water where all four corners have a level, so beside the
/// last such cell the ground must reach the water. With the level (m).
fn floating_shores(pkg: &WorldPackage) -> Vec<(Cell, f64)> {
    let step = i64::from(pkg.samples) - 1;
    let Some(lu) = pkg.landuse.as_ref() else {
        return Vec::new();
    };
    let known = |v: Cell| holders(v.0, v.1, step).any(|(k, _)| pkg.tiles.contains_key(&k));
    let mut out = Vec::new();
    for (key, t) in &lu.tiles {
        let Some(tile) = pkg.tiles.get(key) else {
            continue;
        };
        for &(at, level) in &t.water {
            let level = f64::from(level);
            // The sea ends at the terrain by itself.
            let h = tile.heights.get(at as usize);
            if level <= 0.0 || h.is_none_or(|h| f64::from(*h) >= level - FLOAT_M) {
                continue;
            }
            let (i, k) = (i64::from(at) % (step + 1), i64::from(at) / (step + 1));
            let v = (i64::from(key.x) * step + i, i64::from(key.z) * step + k);
            let (mut full, mut open) = (false, false);
            for (di, dk) in [(-1, -1), (0, -1), (-1, 0), (0, 0)] {
                let corners =
                    [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(a, b)| (v.0 + di + a, v.1 + dk + b));
                if corners.iter().all(|c| water_level(pkg, c.0, c.1).is_some()) {
                    full = true;
                } else if corners.iter().all(|c| known(*c)) {
                    open = true;
                }
            }
            if full && open {
                out.push((v, level));
            }
        }
    }
    out.sort_by_key(|x| x.0);
    out.dedup_by_key(|x| x.0);
    out
}

/// The vertices of the waters of [`BIG_WATER`] points or more (the sea left
/// out: it ends at the terrain).
fn big_waters(pkg: &WorldPackage) -> HashSet<Cell> {
    let step = i64::from(pkg.samples) - 1;
    let mut open: HashSet<Cell> = (pkg.landuse.iter())
        .flat_map(|lu| &lu.tiles)
        .flat_map(|(key, t)| {
            t.water.iter().filter(|w| w.1 > 0.0).map(move |w| {
                let at = i64::from(w.0);
                (
                    i64::from(key.x) * step + at % (step + 1),
                    i64::from(key.z) * step + at / (step + 1),
                )
            })
        })
        .collect();
    let mut out = HashSet::new();
    while let Some(first) = open.iter().next().copied() {
        open.remove(&first);
        let mut body = vec![first];
        let mut at = 0;
        while at < body.len() {
            let v = body[at];
            at += 1;
            for d in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let c = (v.0 + d.0, v.1 + d.1);
                if open.remove(&c) {
                    body.push(c);
                }
            }
        }
        if body.len() >= BIG_WATER {
            out.extend(body);
        }
    }
    out
}

/// The vertices inside a water area (all land-use cells round them coloured
/// as water) whose ground lies at the water's level or a little over it: the
/// water has no bed there and shows in flickering patches. With the level.
fn filled_beds(pkg: &WorldPackage) -> Vec<(Cell, f64)> {
    let step = i64::from(pkg.samples) - 1;
    let Some(lu) = pkg.landuse.as_ref() else {
        return Vec::new();
    };
    let sp = pkg.spacing_m();
    let size = f64::from(pkg.tile_size_m);
    let water = |x: f64, z: f64| {
        let key = TileKey::containing([x, z], size);
        let o = key.origin(size);
        let at = |a: f64| (a / size * f64::from(lu.cells)).floor() as usize;
        lu.tiles.get(&key).is_none_or(|t| {
            t.classes
                .get(at(z - o[1]) * lu.cells as usize + at(x - o[0]))
                == Some(&LandClass::Water)
        })
    };
    let mut out = Vec::new();
    for (key, t) in &lu.tiles {
        let Some(tile) = pkg.tiles.get(key) else {
            continue;
        };
        for &(at, level) in &t.water {
            let l = f64::from(level);
            let Some(h) = tile.heights.get(at as usize).map(|h| f64::from(*h)) else {
                continue;
            };
            if level <= 0.0 || h <= l - BED_UNDER_M || h > l + FILLED_M {
                continue;
            }
            let v = (
                i64::from(key.x) * step + i64::from(at) % (step + 1),
                i64::from(key.z) * step + i64::from(at) / (step + 1),
            );
            let (x, z) = (v.0 as f64 * sp, v.1 as f64 * sp);
            let d = sp * 0.3;
            if [(-d, -d), (d, -d), (-d, d), (d, d)]
                .iter()
                .all(|(a, b)| water(x + a, z + b))
            {
                out.push((v, l));
            }
        }
    }
    out.sort_by_key(|x| x.0);
    out.dedup_by_key(|x| x.0);
    out
}

/// Lets every lake and river end at ground: where the terrain model has no
/// hollow for a pond or a tank, or the water was taken away beside a road,
/// its level ended after a whole cell as a sheet in the air, in steps of
/// 5 m (Andorra, the reservoir at Grau Roig). The ground beside it rises to
/// a shore ([`SHORE_MAX_M`] at most) shaped by the water round it, so its
/// line runs smoothly; beside a road or a house, or with too much missing,
/// the water dries up instead. Cells coloured as water without any get the
/// colour of the ground beside (streams keep theirs). Before a small water
/// dries up it comes down as a whole ([`lower_ponds`]). `roads`: the drawn
/// road points round the given vertices ([`bank_beside_roads`]). `mem`: what
/// the calls for one world remember.
pub fn close_shores(pkg: &mut WorldPackage, mem: &mut Shores, roads: RoadsBeside) -> ShoreStats {
    mem.note_beds(pkg);
    let mut st = ShoreStats::default();
    let sp = pkg.spacing_m();
    let step = i64::from(pkg.samples) - 1;
    let reach = CREST_CELLS * sp;
    let houses = houses(pkg);
    let big = big_waters(pkg);
    let most = |v: Cell| match big.contains(&v) {
        true => BIG_SHORE_MAX_M,
        false => SHORE_MAX_M,
    };
    // First the beds (Vaduz, a park pond, 2026-12-27: its ground within 10 cm
    // of the water everywhere), but not under a road or a house.
    let filled = match mem.tried.is_empty() {
        true => filled_beds(pkg),
        false => Vec::new(),
    };
    if !filled.is_empty() {
        let places: Vec<LeftOut> = filled.iter().map(|x| left_at(x.0, sp)).collect();
        let near = Near::new(roads(pkg, &places), BED_BESIDE_M);
        for (v, l) in filled {
            let q = [v.0 as f64 * sp, v.1 as f64 * sp];
            if near.of(q).next().is_none() && !houses.contains(&v) {
                st.deepened += 1;
                crate::clean::set_vertex(pkg, v.0, v.1, (l - BED_UNDER_M) as f32);
            }
        }
    }
    let mut looks = 0;
    for round in 0..SHORE_ROUNDS + POND_LOOKS {
        let shore = floating_shores(pkg);
        st.left = shore.len();
        if round == 0 {
            st.floating = shore.len();
        }
        if shore.is_empty() {
            break;
        }
        let places: Vec<LeftOut> = shore.iter().map(|x| left_at(x.0, sp)).collect();
        let near = Near::new(roads(pkg, &places), reach);
        // The ground at `v` may rise as far as this: under the lowest road
        // beside it, and hardly at a house (a river under a covered bridge
        // or a boathouse stays a river).
        let cap = |v: Cell| -> f64 {
            let q = [v.0 as f64 * sp, v.1 as f64 * sp];
            let house = match houses.contains(&v) && !big.contains(&v) {
                true => ground(pkg, v, step).map_or(f64::INFINITY, |h| h + HOUSE_MAX_M),
                false => f64::INFINITY,
            };
            near.of(q)
                .map(|(p, _)| p[1] - UNDER_M)
                .fold(house, f64::min)
        };
        let share = |v: Cell| -> f64 {
            const W: [f64; 5] = [1.0, 4.0, 6.0, 4.0, 1.0];
            let mut s = 0.0;
            for (i, a) in W.iter().enumerate() {
                for (k, b) in W.iter().enumerate() {
                    let c = (v.0 + i as i64 - 2, v.1 + k as i64 - 2);
                    if water_level(pkg, c.0, c.1).is_some() {
                        s += a * b / 256.0;
                    }
                }
            }
            s
        };
        // The ground at `v` as a shore for `level`; `None` if there is no
        // room for one.
        let shore_at = |v: Cell, level: f64, most: f64| -> Option<f64> {
            let shaped = level + SHORE_OVER_M.max((SHORE_SHARE - share(v)) * SHORE_SHAPE_M);
            // (Flat under a road that lies just over the water.)
            let to = shaped.min(cap(v));
            let need = to - ground(pkg, v, step)?;
            (to > level - FLOAT_M && need <= most && !mem.tried.contains(&v)).then_some(to)
        };
        let ends: HashMap<Cell, f64> = shore.iter().copied().collect();
        let mut raise: HashMap<Cell, f64> = HashMap::new();
        let mut wider: HashMap<Cell, f64> = HashMap::new();
        let mut dry: Vec<(Cell, f64)> = Vec::new();
        for &(v, level) in &shore {
            if mem.tried.contains(&v) {
                dry.push((v, level - ground(pkg, v, step).unwrap_or(level)));
                continue;
            }
            // The shore lies outside the water: the vertices round it get
            // its level and the ground over it, so the pond keeps its size.
            let mut open = false;
            for (i, k) in (-1..=1).flat_map(|i| (-1..=1).map(move |k| (i, k))) {
                let c = (v.0 + i, v.1 + k);
                if water_level(pkg, c.0, c.1).is_some() {
                    continue;
                }
                let holds = holders(c.0, c.1, step).any(|(key, _)| {
                    pkg.landuse
                        .as_ref()
                        .is_some_and(|l| l.tiles.contains_key(&key))
                });
                let holds = holds && !mem.round.contains(&v);
                match shore_at(c, level, most(v)).filter(|_| holds) {
                    Some(to) => {
                        // (No water over the ground out there: beside a path
                        // as high as the water it slopes down to it.)
                        let l = wider.entry(c).or_insert(level);
                        *l = l.min(level).min(to);
                        let up = raise.entry(c).or_insert(to);
                        *up = up.max(to).min(cap(c));
                    }
                    None => open = true,
                }
            }
            // Its bed, up to a flat beach.
            let bed = level + ((SHORE_SHARE - share(v)) * SHORE_SHAPE_M).min(-BED_UNDER_M);
            if !open {
                raise.insert(v, bed.min(cap(v)));
                continue;
            }
            // No room outside (a road, a house): the last vertex itself.
            match shore_at(v, level, most(v)) {
                Some(to) => drop(raise.insert(v, to)),
                None => dry.push((v, level - ground(pkg, v, step).unwrap_or(level))),
            }
        }
        // A small water comes down first as far as that keeps it. (At `v` it
        // must meet the ground as it is, or as it may rise there.)
        let high: Vec<(Cell, f64)> = (dry.iter())
            .map(|&(v, need)| {
                let as_is = need - FLOAT_M;
                let (l, c) = (ends[&v], cap(v));
                let raised = (l - FLOAT_M - c).max(need + SHORE_OVER_M - most(v));
                let by = match mem.tried.contains(&v) {
                    true => as_is,
                    false => as_is.min(raised),
                };
                (v, by.max(0.0) + 0.02)
            })
            .collect();
        let fallen = match looks < POND_LOOKS {
            true => lower_ponds(pkg, &high, mem, roads, true),
            false => 0,
        };
        if fallen > 0 {
            looks += 1;
            st.ponds += fallen;
            continue;
        }
        // First what dries up: a shore raised for water that goes the next
        // round would stand as a mound.
        if !dry.is_empty() {
            for (v, need) in dry {
                let l = ends[&v];
                st.dry.push([v.0 as f64 * sp, v.1 as f64 * sp, l, need]);
                set_level(pkg, v, step, None);
            }
            continue;
        }
        for (v, l) in wider {
            mem.round.insert(v);
            set_level(pkg, v, step, Some(l as f32));
        }
        let mut up: Vec<(Cell, f64)> = raise.into_iter().collect();
        up.sort_by_key(|x| x.0);
        for (v, to) in up {
            let h = ground(pkg, v, step).unwrap_or(to);
            if to <= h {
                continue;
            }
            st.raised += 1;
            st.max_raised_m = st.max_raised_m.max(to - h);
            if water_level(pkg, v.0, v.1).is_none_or(|l| to > l - FLOAT_M) {
                mem.tried.insert(v);
            }
            crate::clean::set_vertex(pkg, v.0, v.1, to as f32);
        }
    }
    st.left = floating_shores(pkg).len();
    st.recoloured = recolour_all_dry(pkg);
    st
}

/// What [`fill_dried`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FillStats {
    /// Vertices raised, by how much at most (m) and over how much ground
    /// (m³).
    pub raised: usize,
    pub max_raised_m: f64,
    pub volume_m3: f64,
}

/// The ground over a dried bed is found to this (m), in so many rounds at
/// most.
const FILL_TOL_M: f64 = 0.001;
const FILL_ROUNDS: usize = 4000;

/// Fills the beds of the waters that dried up back to the land round them:
/// the bed was dug for water ([`WATER_DEPTH_M`], and again with every level
/// that came down before it was given up after all), and without any the
/// ground kept a hollow of up to 3.4 m (Tenerife, 2026-12-28, beside the road
/// at 15438, -12318). The new ground is a skin stretched over the bed from
/// the land round it (the level, where water is left beside it); it lies
/// under every road beside it and hardly rises at a house. Ground is only
/// ever raised. After the last look at the shores: what is filled is no bed
/// any more, so a second call does nothing.
pub fn fill_dried(pkg: &mut WorldPackage, mem: &mut Shores, roads: RoadsBeside) -> FillStats {
    let mut st = FillStats::default();
    let sp = pkg.spacing_m();
    let step = i64::from(pkg.samples) - 1;
    let mut dry: Vec<Cell> = (mem.beds.take().unwrap_or_default().into_iter())
        .filter(|v| water_level(pkg, v.0, v.1).is_none() && ground(pkg, *v, step).is_some())
        .collect();
    mem.beds = Some(HashSet::new());
    if dry.is_empty() {
        return st;
    }
    dry.sort_unstable();
    let places: Vec<LeftOut> = dry.iter().map(|v| left_at(*v, sp)).collect();
    let near = Near::new(roads(pkg, &places), CREST_CELLS * sp);
    let houses = houses(pkg);
    let index: HashMap<Cell, usize> = dry.iter().enumerate().map(|(i, v)| (*v, i)).collect();
    let was: Vec<f64> = (dry.iter())
        .map(|v| ground(pkg, *v, step).expect("looked at above"))
        .collect();
    let cap: Vec<f64> = (dry.iter().zip(&was))
        .map(|(v, h)| {
            let house = match houses.contains(v) {
                true => h + HOUSE_MAX_M,
                false => f64::INFINITY,
            };
            near.of([v.0 as f64 * sp, v.1 as f64 * sp])
                .map(|(p, _)| p[1] - UNDER_M)
                .fold(house, f64::min)
                .max(*h)
        })
        .collect();
    // Of each vertex its neighbours: another dry one, or the land's height.
    let beside: Vec<Vec<Result<usize, f64>>> = (dry.iter())
        .map(|v| {
            [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .iter()
                .map(|(i, k)| (v.0 + i, v.1 + k))
                .filter_map(|c| match index.get(&c) {
                    Some(i) => Some(Ok(*i)),
                    None => {
                        let h = ground(pkg, c, step)?;
                        Some(Err(
                            water_level(pkg, c.0, c.1).map_or(h, |l| h.max(l + SHORE_OVER_M))
                        ))
                    }
                })
                .collect()
        })
        .collect();
    let mut to = was.clone();
    for _ in 0..FILL_ROUNDS {
        let mut moved = 0.0f64;
        for i in 0..to.len() {
            let n = beside[i].len();
            if n == 0 {
                continue;
            }
            let sum: f64 = (beside[i].iter())
                .map(|b| b.map_or_else(|h| h, |j| to[j]))
                .sum();
            let h = (sum / n as f64).clamp(was[i], cap[i]);
            moved = moved.max((h - to[i]).abs());
            to[i] = h;
        }
        if moved < FILL_TOL_M {
            break;
        }
    }
    for ((v, was), to) in dry.iter().zip(was).zip(to) {
        let up = to - was;
        if up < 0.01 {
            continue;
        }
        st.raised += 1;
        st.max_raised_m = st.max_raised_m.max(up);
        st.volume_m3 += up * sp * sp;
        crate::clean::set_vertex(pkg, v.0, v.1, to as f32);
    }
    st
}

fn ground(pkg: &WorldPackage, v: Cell, step: i64) -> Option<f64> {
    holders(v.0, v.1, step)
        .find_map(|(key, at)| pkg.tiles.get(&key)?.heights.get(at))
        .map(|h| f64::from(*h))
}

/// Sets a vertex' water level in every tile that holds it, or takes it away.
fn set_level(pkg: &mut WorldPackage, v: Cell, step: i64, to: Option<f32>) {
    let Some(lu) = pkg.landuse.as_mut() else {
        return;
    };
    for (key, at) in holders(v.0, v.1, step) {
        let idx = at as u32;
        let Some(t) = lu.tiles.get_mut(&key) else {
            continue;
        };
        match (t.water.binary_search_by_key(&idx, |w| w.0), to) {
            (Ok(at), Some(l)) => t.water[at].1 = l,
            (Err(at), Some(l)) => t.water.insert(at, (idx, l)),
            (Ok(at), None) => drop(t.water.remove(at)),
            (Err(_), None) => {}
        }
    }
}

/// Of nine places in a land-use cell so many lie under a stream where the
/// cell is its colour.
const STREAM_CELL: usize = 5;

/// [`recolour_dry`] of every cell of the package that no stream covers.
fn recolour_all_dry(pkg: &mut WorldPackage) -> usize {
    let streams = StreamCells::new(pkg);
    let Some(lu) = pkg.landuse.as_ref() else {
        return 0;
    };
    let n = i64::from(lu.cells);
    let cell_m = f64::from(pkg.tile_size_m) / n as f64;
    // (A brook through a cell is its ribbon, not the whole cell: the ground
    // on both its banks was blue, Liechtenstein, 2026-12-28.)
    let free = |c: Cell| {
        const AT: [f64; 3] = [0.1, 0.5, 0.9];
        let under = (AT.iter().flat_map(|a| AT.map(|b| [*a, b])))
            .filter(|[a, b]| {
                streams.holds([(c.0 as f64 + a) * cell_m, 0.0, (c.1 as f64 + b) * cell_m])
            })
            .count();
        under < STREAM_CELL
    };
    let cells = (lu.tiles.iter())
        .filter(|(k, _)| pkg.tiles.contains_key(k))
        .flat_map(|(key, t)| {
            let o = (i64::from(key.x) * n, i64::from(key.z) * n);
            (t.classes.iter().enumerate())
                .filter(|(_, c)| **c == LandClass::Water)
                .map(move |(i, _)| (o.0 + i as i64 % n, o.1 + i as i64 / n))
        })
        .filter(|c| free(*c))
        .collect();
    recolour_cells(pkg, cells)
}

/// Gives the land-use cells round the vertices `changed` that are coloured
/// as water but show none the class of the nearest ground beside them.
fn recolour_dry(pkg: &mut WorldPackage, changed: &HashSet<Cell>) -> usize {
    let Some(lu) = pkg.landuse.as_ref() else {
        return 0;
    };
    let sp = pkg.spacing_m();
    let cell_m = f64::from(pkg.tile_size_m) / f64::from(lu.cells);
    let mut cells: Vec<Cell> = changed
        .iter()
        .flat_map(|v| {
            let (lo, hi) = (
                [v.0 - 1, v.1 - 1].map(|a| (a as f64 * sp / cell_m).floor() as i64),
                [v.0 + 1, v.1 + 1].map(|a| (a as f64 * sp / cell_m).ceil() as i64),
            );
            (lo[0]..hi[0]).flat_map(move |i| (lo[1]..hi[1]).map(move |k| (i, k)))
        })
        .collect();
    cells.sort_unstable();
    cells.dedup();
    recolour_cells(pkg, cells)
}

/// Gives those of `cells` that are coloured as water but show none the class
/// of the nearest ground beside them.
fn recolour_cells(pkg: &mut WorldPackage, cells: Vec<Cell>) -> usize {
    const LOOK_CELLS: i64 = 12;
    let sp = pkg.spacing_m();
    let size = f64::from(pkg.tile_size_m);
    let Some(lu) = pkg.landuse.as_ref() else {
        return 0;
    };
    let n = i64::from(lu.cells);
    let cell_m = size / n as f64;
    let split = |c: Cell| {
        let key = TileKey {
            x: c.0.div_euclid(n) as i32,
            z: c.1.div_euclid(n) as i32,
        };
        (key, (c.1.rem_euclid(n) * n + c.0.rem_euclid(n)) as usize)
    };
    let class = |c: Cell| {
        let (key, at) = split(c);
        lu.tiles.get(&key)?.classes.get(at).copied()
    };
    // Whether water shows at a cell's middle: over the ground, all three
    // vertices of the triangle with a level.
    let wet = |c: Cell| {
        let (x, z) = ((c.0 as f64 + 0.5) * cell_m, (c.1 as f64 + 0.5) * cell_m);
        let g = pkg.surface_height(x, z).unwrap_or(f64::INFINITY);
        let v = ((x / sp).floor() as i64, (z / sp).floor() as i64);
        let all = [(0, 0), (1, 0), (0, 1), (1, 1)]
            .iter()
            .all(|(i, k)| water_level(pkg, v.0 + i, v.1 + k).is_some());
        all && Under::at(x, z, sp, g, &|i, k| water_level(pkg, i, k)).is_some()
    };
    let new: Vec<(Cell, LandClass)> = cells
        .into_iter()
        .filter(|c| class(*c) == Some(LandClass::Water) && !wet(*c))
        .map(|c| {
            let near = (-LOOK_CELLS..=LOOK_CELLS)
                .flat_map(|i| (-LOOK_CELLS..=LOOK_CELLS).map(move |k| (i, k)))
                .filter_map(|(i, k)| {
                    let to = class((c.0 + i, c.1 + k))?;
                    (to != LandClass::Water).then_some((i * i + k * k, i, k, to))
                })
                .min_by_key(|x| (x.0, x.1, x.2));
            (c, near.map_or(LandClass::Default, |x| x.3))
        })
        .collect();
    let lu = pkg.landuse.as_mut().expect("just read");
    for &(c, to) in &new {
        let (key, at) = split(c);
        if let Some(t) = lu.tiles.get_mut(&key) {
            t.classes[at] = to;
        }
    }
    new.len()
}

/// A vertex of the terrain grid, or a cell of another.
pub type Cell = (i64, i64);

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
