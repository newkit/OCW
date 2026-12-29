//! Where the trees of a package stand (spec §4.6; moved from the renderer
//! for spec §14 Phase 12, K3): a jittered 8 m grid per tile, each
//! candidate kept with the chance of its land class, never near a road
//! (3 m beyond the edge) or under a building, never on rock faces. Pure
//! and deterministic: the renderer draws these trees, the world builder
//! writes which cells hold one into the section `OBST` (as the class of
//! the tree, [`tree_cells`]) and the server rebuilds their trunks from it
//! ([`trunks_from_cells`]) – the same trees everywhere, without the land
//! use or the terrain on the server.
//!
//! With the measured forest of spec §14 Phase 8 T3 (section `FRST`,
//! [`crate::forest`]) the land use stays the outline – where woods, fields
//! and towns are – and the measured tree cover density sets each
//! candidate's chance inside it ([`chance_with_density`]): dense woods,
//! clearings and open woodland, hedges and tree rows in the fields; each
//! tree's leaf type comes from the measured broadleaf share
//! ([`measured_leaf`]).
//!
//! With the fields and mapped trees of spec §14 Phase 8 T8 (section `VEGE`,
//! [`crate::vegetation`]) the grid leaves the cells of plantations in rows
//! (orchards, vineyards, bananas: [`crate::plantings`]) and the 8 m cells
//! of mapped trees empty, and nothing grows on the Teide's summit cone
//! ([`crate::flora::alive`]); the species of each tree is the renderer's
//! choice by the regional rules ([`crate::flora::pick_species`]).

use crate::forest::ForestTile;
use crate::landuse::{LandClass, LandUseTile};
use crate::package::{Tile, TileKey, WorldPackage};

/// The grid of tree candidates (m).
pub const TREE_CELL_M: f64 = 8.0;
/// Radius of a tree's trunk at the ground per unit of its scale (m; the
/// drawn trunk is a cone of this radius, 2.2 m high per unit).
pub const TRUNK_RADIUS_M: f64 = 0.25;

/// Where a tree stands (foot of the trunk, package metres) and its scale.
pub type TreeSite = ([f32; 3], f32);

/// The hash of the tree placement (seed: 1 the chance, 2 / 3 the jitter
/// along x / z, 4 the scale, 7 the placeholder patches, 11 the crown
/// shade): uniform in [0, 1).
pub fn hash(x: i64, z: i64, seed: u64) -> f32 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (z as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ seed;
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    (h >> 40) as f32 / (1u64 << 24) as f32
}

/// Chance of a tree per 8 m × 8 m cell and the scale range, by land class.
pub fn tree_density(class: LandClass) -> (f32, f32, f32) {
    match class {
        LandClass::Forest => (0.85, 0.8, 1.5),
        LandClass::Orchard => (0.45, 0.45, 0.65),
        LandClass::Scrub => (0.3, 0.35, 0.6),
        LandClass::Park => (0.1, 0.7, 1.2),
        LandClass::Residential => (0.06, 0.6, 1.0),
        LandClass::Wetland => (0.05, 0.5, 0.9),
        LandClass::Default | LandClass::Meadow | LandClass::Farmland => (0.012, 0.7, 1.3),
        LandClass::Commercial | LandClass::Industrial => (0.01, 0.6, 1.0),
        LandClass::Vineyard
        | LandClass::Water
        | LandClass::Rock
        | LandClass::Scree
        | LandClass::Glacier
        | LandClass::Bare => (0.0, 1.0, 1.0),
    }
}

/// Tree cover density at which a forest cell gets its land class's full
/// chance (0.85 per cell; HRL tree cover of closed woods is 80 – 95 %).
pub const FULL_COVER: f32 = 0.8;
/// The least chance a forest cell keeps of its class's (a clearing, a
/// fresh cut or an outline drawn too wide still has a few trees).
pub const FOREST_FLOOR: f32 = 0.06;
/// Chance per unit of measured cover outside forests (hedges, tree rows,
/// gardens, unmapped copses: up to 0.6 per cell under full cover).
pub const OPEN_PER_COVER: f32 = 0.6;
/// The highest chance of a tree per cell.
pub const MAX_CHANCE: f32 = 0.95;

/// The chance of a tree per cell of land class `class` (its chance by
/// land use `base`, [`tree_density`]) where the tree cover density is
/// `density` (0 … 100 %, spec §14 Phase 8 T3): in forests proportional
/// to the cover (full at [`FULL_COVER`], at least [`FOREST_FLOOR`] of
/// the class's), outside forests the class's chance or more where trees
/// were measured ([`OPEN_PER_COVER`]); never more than [`MAX_CHANCE`].
/// Classes without trees (water, rock, vineyards …) stay without: the
/// land use is the outline.
pub fn chance_with_density(class: LandClass, base: f32, density: u8) -> f32 {
    if base <= 0.0 {
        return 0.0;
    }
    let d = f32::from(density.min(100)) / 100.0;
    match class {
        LandClass::Forest => (base * d / FULL_COVER).clamp(base * FOREST_FLOOR, MAX_CHANCE),
        _ => base.max(OPEN_PER_COVER * d).min(MAX_CHANCE),
    }
}

/// The chance of a tree per cell of `class` at local `(x, z)` of tile
/// `key`: by the measured density where the package has it, else by the
/// land use ([`tree_density`]).
pub fn tree_chance(
    forest: Option<(&ForestTile, u32)>,
    key: TileKey,
    tile_size: f64,
    class: LandClass,
    x: f64,
    z: f64,
) -> f32 {
    let base = tree_density(class).0;
    match forest.and_then(|(t, cells)| t.at(key, tile_size, cells, x, z)) {
        Some(c) => chance_with_density(class, base, c.density),
        None => base,
    }
}

/// The measured forest of a tile, if the package has it (section `FRST`).
pub fn tile_forest(pkg: &WorldPackage, key: TileKey) -> Option<(&ForestTile, u32)> {
    let f = pkg.look.forest.as_ref()?;
    Some((f.tiles.get(&key)?, f.cells))
}

/// The land use of a tile, if the package has it.
pub fn tile_landuse(pkg: &WorldPackage, key: TileKey) -> Option<(&LandUseTile, u32)> {
    let l = pkg.landuse.as_ref()?;
    Some((l.tiles.get(&key)?, l.cells))
}

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] * b[0]) + (a[1] * b[1])
}

/// Land-use cells of a tile where no tree may stand: near the road strips
/// (3 m beyond the edge) and under buildings (plus 1.5 m), also buildings
/// of the neighbouring tiles that reach into this one.
pub fn blocked_cells(pkg: &WorldPackage, tile: &Tile, cells: u32) -> Vec<bool> {
    let n = cells as usize;
    blocked_cells_in(pkg, tile, cells, 0..n, 0..n)
}

/// [`blocked_cells`] for the land-use cells of columns `cols` and rows
/// `rows` only (the others stay `false`): each cell is decided alone, so a
/// window gives the same answer as the whole tile (the trunks made on
/// demand off the road, [`crate::woods`]).
pub fn blocked_cells_in(
    pkg: &WorldPackage,
    tile: &Tile,
    cells: u32,
    cols: std::ops::Range<usize>,
    rows: std::ops::Range<usize>,
) -> Vec<bool> {
    let size = pkg.tile_size_m;
    let o = tile.key.origin(f64::from(size));
    let (ox, oz) = (o[0] as f32, o[1] as f32);
    let n = cells as usize;
    let cs = size / cells as f32;
    let mut blocked = vec![false; n * n];
    let cell_range = |lo: f32, hi: f32, origin: f32, within: &std::ops::Range<usize>| {
        let a = ((lo - origin) / cs).floor().max(0.0) as usize;
        let b = (((hi - origin) / cs).floor() + 1.0).clamp(0.0, n as f32) as usize;
        a.max(within.start)..b.min(within.end)
    };
    for r in &tile.roads {
        // A cell is blocked if its centre is within the reach (half a cell
        // diagonal more, so no part of a blocked tree's cell is missed).
        let reach = r.width_m / 2.0 + 3.0 + cs * 0.71;
        for w in r.points.windows(2) {
            let (a, b) = ([w[0][0], w[0][2]], [w[1][0], w[1][2]]);
            let ab = sub(b, a);
            for k in cell_range(a[1].min(b[1]) - reach, a[1].max(b[1]) + reach, oz, &rows) {
                for i in cell_range(a[0].min(b[0]) - reach, a[0].max(b[0]) + reach, ox, &cols) {
                    let p = [ox + (i as f32 + 0.5) * cs, oz + (k as f32 + 0.5) * cs];
                    let l2 = dot(ab, ab);
                    let t = if l2 > 0.0 {
                        (dot(sub(p, a), ab) / l2).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let d = sub(p, [a[0] + ab[0] * t, a[1] + ab[1] * t]);
                    if dot(d, d).sqrt() <= reach {
                        blocked[k * n + i] = true;
                    }
                }
            }
        }
    }
    if let Some(all) = &pkg.buildings {
        for dz in -1..=1 {
            for dx in -1..=1 {
                let key = TileKey {
                    x: tile.key.x + dx,
                    z: tile.key.z + dz,
                };
                for b in all.get(&key).into_iter().flatten() {
                    let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
                    for p in &b.outline {
                        lo = [lo[0].min(p[0]), lo[1].min(p[1])];
                        hi = [hi[0].max(p[0]), hi[1].max(p[1])];
                    }
                    for k in cell_range(lo[1] - 1.5, hi[1] + 1.5, oz, &rows) {
                        for i in cell_range(lo[0] - 1.5, hi[0] + 1.5, ox, &cols) {
                            blocked[k * n + i] = true;
                        }
                    }
                }
            }
        }
    }
    blocked
}

/// Terrain height at (x, z) and whether it is a rock face there.
fn ground_and_steep(pkg: &WorldPackage, x: f64, z: f64) -> Option<(f64, bool)> {
    let (y, yx, yz) = (
        pkg.height(x, z)?,
        pkg.height(x + 2.0, z)?,
        pkg.height(x, z + 2.0)?,
    );
    Some((y, ((yx - y).powi(2) + (yz - y).powi(2)).sqrt() / 2.0 > 0.8))
}

/// Tree candidates per tile side.
pub fn cells_per_side(tile_size_m: f32) -> usize {
    (f64::from(tile_size_m) / TREE_CELL_M) as usize
}

/// The global grid cell of candidate `(i, k)` of a tile.
fn global_cell(key: TileKey, per_side: i64, i: i64, k: i64) -> (i64, i64) {
    (
        i64::from(key.x) * per_side + i,
        i64::from(key.z) * per_side + k,
    )
}

/// Where the tree of candidate `(i, k)` of a tile stands (x, z) and its
/// scale for land class `class`.
pub fn tree_at(
    key: TileKey,
    tile_size_m: f32,
    i: usize,
    k: usize,
    class: LandClass,
) -> ([f64; 2], f32) {
    let size = f64::from(tile_size_m);
    let o = key.origin(size);
    let per_side = cells_per_side(tile_size_m) as i64;
    let (gx, gz) = global_cell(key, per_side, i as i64, k as i64);
    let x = o[0] + (i as f64 + f64::from(hash(gx, gz, 2))) * TREE_CELL_M;
    let z = o[1] + (k as f64 + f64::from(hash(gx, gz, 3))) * TREE_CELL_M;
    let (_, s0, s1) = tree_density(class);
    ([x, z], s0 + (s1 - s0) * hash(gx, gz, 4))
}

/// The trees of a tile by land use, as `(candidate index i + k · side,
/// land class, foot, scale)`: a jittered 8 m grid, each candidate kept
/// with the chance of its class ([`tree_density`]), not in blocked cells
/// ([`blocked_cells`]) and not on rock faces.
fn landuse_trees(
    pkg: &WorldPackage,
    tile: &Tile,
    lu: &LandUseTile,
    cells: u32,
) -> Vec<(usize, LandClass, [f32; 3], f32)> {
    let side = cells_per_side(pkg.tile_size_m);
    landuse_trees_in(pkg, tile, lu, cells, 0..side, 0..side)
}

/// [`landuse_trees`] for the candidates of columns `cols` and rows `rows`
/// of the tile's grid only: the same trees as the whole tile's there (each
/// candidate is decided alone; the land-use cells it needs are checked for
/// roads and buildings within the window, [`blocked_cells_in`]).
pub(crate) fn landuse_trees_in(
    pkg: &WorldPackage,
    tile: &Tile,
    lu: &LandUseTile,
    cells: u32,
    cols: std::ops::Range<usize>,
    rows: std::ops::Range<usize>,
) -> Vec<(usize, LandClass, [f32; 3], f32)> {
    let size = f64::from(pkg.tile_size_m);
    let o = tile.key.origin(size);
    let per_side = cells_per_side(pkg.tile_size_m) as i64;
    let n = cells as usize;
    let cs = size / f64::from(cells);
    let whole = cols.start == 0
        && rows.start == 0
        && cols.end >= per_side as usize
        && rows.end >= per_side as usize;
    let blocked = if whole {
        blocked_cells(pkg, tile, cells)
    } else {
        // The land-use cells the window's candidates can fall in.
        let lu_of = |r: &std::ops::Range<usize>| {
            let a = ((r.start as f64 * TREE_CELL_M / cs) as usize).min(n);
            let b = (((r.end as f64 * TREE_CELL_M / cs) as usize) + 1).min(n);
            a..b
        };
        blocked_cells_in(pkg, tile, cells, lu_of(&cols), lu_of(&rows))
    };
    let forest = tile_forest(pkg, tile.key);
    // The fields and mapped trees (section VEGE, spec §14 Phase 8 T8):
    // plantations in rows and mapped trees take the place of the grid's.
    let mapped = crate::plantings::mapped_cells(pkg, tile.key);
    let region = crate::flora::FloraRegion::at(pkg.origin.0, pkg.origin.1);
    // No tree on a road (the rule of 2026-11-28, [`crate::road_clear`]):
    // every road surface near the tile, not only its own strips.
    let roads = crate::road_clear::RoadSpace::for_structures(pkg, tile.key);
    let gt = crate::flora::GridTrees::of_tile(pkg, tile.key);
    let mut sites = Vec::new();
    let (cols, rows) = (
        cols.start as i64..(cols.end as i64).min(per_side),
        rows.start as i64..(rows.end as i64).min(per_side),
    );
    for k in rows {
        for i in cols.clone() {
            let (gx, gz) = global_cell(tile.key, per_side, i, k);
            let x = o[0] + (i as f64 + f64::from(hash(gx, gz, 2))) * TREE_CELL_M;
            let z = o[1] + (k as f64 + f64::from(hash(gx, gz, 3))) * TREE_CELL_M;
            let (c, r) = (
                (((x - o[0]) / cs) as usize).min(n - 1),
                (((z - o[1]) / cs) as usize).min(n - 1),
            );
            let class = lu.classes[r * n + c];
            let (_, s0, s1) = tree_density(class);
            let chance = tree_chance(forest, tile.key, size, class, x, z);
            if hash(gx, gz, 1) >= chance || blocked[r * n + c] {
                continue;
            }
            if mapped.binary_search(&(gx, gz)).is_ok() || crate::plantings::planted(pkg, x, z) {
                continue;
            }
            let Some((y, too_steep)) = ground_and_steep(pkg, x, z) else {
                continue;
            };
            if too_steep {
                continue;
            }
            // Bare summits (the Teide's cone above 3 000 m).
            let alive = crate::flora::alive(region, y);
            if alive < 1.0 && hash(gx, gz, 36) >= alive {
                continue;
            }
            let s = s0 + (s1 - s0) * hash(gx, gz, 4);
            let foot = [x as f32, y as f32 - 0.3, z as f32];
            if !road_clear_tree(pkg, &roads, &gt, Some(class), foot, s) {
                continue;
            }
            sites.push((
                (k * per_side + i) as usize,
                class,
                [x as f32, y as f32 - 0.3, z as f32],
                s,
            ));
        }
    }
    sites
}

/// No tree's trunk is thicker (its radius, m).
const MAX_TRUNK_M: f64 = 1.5;

/// Whether the grid's tree of land class `class` at `foot` with the grid's
/// scale `s` stands off every road surface of `roads`, drawn as the
/// renderer draws it ([`crate::flora::GridTrees::tree`]; the rule of
/// 2026-11-28, [`crate::road_clear`]).
fn road_clear_tree(
    pkg: &WorldPackage,
    roads: &crate::road_clear::RoadSpace,
    gt: &crate::flora::GridTrees,
    class: Option<LandClass>,
    foot: [f32; 3],
    s: f32,
) -> bool {
    let p = [f64::from(foot[0]), f64::from(foot[2])];
    // The widest trunk first: only what stands at the water needs its own.
    if !roads.in_water(p, MAX_TRUNK_M) && !roads.near(p, crate::road_clear::MAX_REACH_M) {
        return true;
    }
    let (sp, scale) = gt.tree(pkg, class, foot, s);
    roads.clear(
        foot.map(f64::from),
        &crate::road_clear::PlantShape::of(sp, scale),
    )
}

/// Trees by land use (see [`landuse_trees`]).
pub fn landuse_tree_sites(
    pkg: &WorldPackage,
    tile: &Tile,
    lu: &LandUseTile,
    cells: u32,
) -> Vec<TreeSite> {
    landuse_trees(pkg, tile, lu, cells)
        .into_iter()
        .map(|(_, _, p, s)| (p, s))
        .collect()
}

/// Provisional vegetation (packages without land use): trees on a
/// jittered grid in patches, not on steep rock and never on a road.
pub fn placeholder_tree_sites(pkg: &WorldPackage, tile: &Tile) -> Vec<TreeSite> {
    let size = f64::from(pkg.tile_size_m);
    let o = tile.key.origin(size);
    let cell = 18.0;
    let cells = (size / cell) as i64;
    let mut sites = Vec::new();
    let roads = crate::road_clear::RoadSpace::for_structures(pkg, tile.key);
    let gt = crate::flora::GridTrees::of_tile(pkg, tile.key);
    let road_pts: Vec<([f32; 2], f32)> = tile
        .roads
        .iter()
        .flat_map(|r| {
            r.points
                .iter()
                .map(move |p| ([p[0], p[2]], r.width_m / 2.0 + 5.0))
        })
        .collect();
    for k in 0..cells {
        for i in 0..cells {
            let (gx, gz) = (tile.key.x as i64 * cells + i, tile.key.z as i64 * cells + k);
            // Forest patches: coarse noise from a 6 × 6-cell lattice.
            let patch = hash(gx.div_euclid(6), gz.div_euclid(6), 7);
            if hash(gx, gz, 1) > patch * 0.9 {
                continue;
            }
            let x = o[0] + (i as f64 + f64::from(hash(gx, gz, 2))) * cell;
            let z = o[1] + (k as f64 + f64::from(hash(gx, gz, 3))) * cell;
            let p2 = [x as f32, z as f32];
            if road_pts.iter().any(|(q, r)| {
                let d = sub(*q, p2);
                dot(d, d) < r * r
            }) {
                continue;
            }
            let Some((y, too_steep)) = ground_and_steep(pkg, x, z) else {
                continue;
            };
            if too_steep {
                continue; // rock faces
            }
            let s = 0.7 + 0.7 * hash(gx, gz, 4);
            let foot = [x as f32, y as f32 - 0.3, z as f32];
            if !road_clear_tree(pkg, &roads, &gt, None, foot, s) {
                continue;
            }
            sites.push((foot, s));
        }
    }
    sites
}

/// Where the trees of a tile stand: from the land use if the package has
/// it, else provisional patches.
pub fn tree_sites(pkg: &WorldPackage, tile: &Tile) -> Vec<TreeSite> {
    match tile_landuse(pkg, tile.key) {
        Some((lu, cells)) => landuse_tree_sites(pkg, tile, lu, cells),
        None => placeholder_tree_sites(pkg, tile),
    }
}

/// The trees of a tile with the land class each stands in (`None`: the
/// provisional patches of packages without land use) – the seasons need
/// it for the leaf type (spec §14 Phase 9, S8).
pub fn classed_tree_sites(pkg: &WorldPackage, tile: &Tile) -> Vec<(TreeSite, Option<LandClass>)> {
    match tile_landuse(pkg, tile.key) {
        Some((lu, cells)) => landuse_trees(pkg, tile, lu, cells)
            .into_iter()
            .map(|(_, c, p, s)| ((p, s), Some(c)))
            .collect(),
        None => placeholder_tree_sites(pkg, tile)
            .into_iter()
            .map(|t| (t, None))
            .collect(),
    }
}

/// The dominant leaf type of the trees at a place, as measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DominantLeaf {
    Broadleaved,
    Coniferous,
}

/// The measured leaf type of a tree standing at (x, z) (package metres),
/// from the forest type of spec §14 Phase 8 T3 (section `FRST`: the
/// Copernicus HRL *Dominant Leaf Type*, 10 m, as the broadleaf share of
/// each cell): broadleaved with the cell's share, decided by the hash of
/// the position (seed 17, 25 cm steps), so a mixed cell gets both and every
/// run the same. `None` – the renderer then falls back to the regional mix
/// by altitude and land use (`ocw_sky::season::LeafMix`, spec §14 Phase 9,
/// S8) – in packages without the section and where no trees were measured.
pub fn measured_leaf(pkg: &WorldPackage, x: f64, z: f64) -> Option<DominantLeaf> {
    let share = pkg
        .look
        .forest
        .as_ref()?
        .cell(f64::from(pkg.tile_size_m), x, z)?
        .broadleaf?;
    Some(leaf_of_share(share, x, z))
}

/// Broadleaved or coniferous for a tree at (x, z) in a cell with broadleaf
/// share `share` (0 … 100 %).
pub fn leaf_of_share(share: u8, x: f64, z: f64) -> DominantLeaf {
    let pick = hash((x * 4.0).floor() as i64, (z * 4.0).floor() as i64, 17);
    if pick * 100.0 < f32::from(share) {
        DominantLeaf::Broadleaved
    } else {
        DominantLeaf::Coniferous
    }
}

/// The trees of a tile as one byte per candidate cell (row-major along
/// +z, [`cells_per_side`]²): 0 = no tree, else the tree's land class
/// code plus 1 (its scale range, [`tree_density`]). `keep` decides by the foot
/// (x, z) which trees are written (the world builder: within reach of the
/// roads). `None` without land use (the placeholder trees are not
/// stored).
pub fn tree_cells(
    pkg: &WorldPackage,
    tile: &Tile,
    keep: impl Fn([f64; 2]) -> bool,
) -> Option<Vec<u8>> {
    let (lu, cells) = tile_landuse(pkg, tile.key)?;
    let side = cells_per_side(pkg.tile_size_m);
    let mut out = vec![0u8; side * side];
    for (idx, class, p, _) in landuse_trees(pkg, tile, lu, cells) {
        if keep([f64::from(p[0]), f64::from(p[2])]) {
            out[idx] = class.code() + 1;
        }
    }
    Some(out)
}

/// The trunks (centre x, z and radius, m) of the trees `cells` holds
/// ([`tree_cells`]) on tile `key`.
pub fn trunks_from_cells(key: TileKey, tile_size_m: f32, cells: &[u8]) -> Vec<([f64; 2], f64)> {
    let side = cells_per_side(tile_size_m);
    cells
        .iter()
        .enumerate()
        .filter(|(_, c)| **c != 0)
        .filter_map(|(idx, c)| {
            let class = LandClass::from_code(c - 1)?;
            let (p, s) = tree_at(key, tile_size_m, idx % side, idx / side, class);
            Some((p, TRUNK_RADIUS_M * f64::from(s)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::landuse::LandUse;
    use std::collections::BTreeMap;

    fn forest_package() -> WorldPackage {
        let key = TileKey { x: 0, z: 0 };
        let n = 11u32;
        let tile = Tile {
            key,
            heights: vec![100.0; (n * n) as usize],
            roads: Vec::new(),
        };
        WorldPackage {
            name: "Forest".into(),
            origin: (47.0, 9.0),
            tile_size_m: 1000.0,
            samples: n,
            tiles: BTreeMap::from([(key, tile)]),
            graph: None,
            landuse: Some(LandUse {
                cells: 4,
                tiles: BTreeMap::from([(
                    key,
                    LandUseTile {
                        classes: vec![LandClass::Forest; 16],
                        water: Vec::new(),
                    },
                )]),
            }),
            buildings: None,
            bridges: None,
            routes: Vec::new(),
            region: None,
            time_zone: None,
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        }
    }

    /// `forest_package` with a measured forest: the west half (x < 500)
    /// dense conifers (90 %), the north-east quarter open woodland of
    /// broadleaves (20 %), the land use forest there; the south-east quarter
    /// meadow without trees but for a hedge of full cover along z 100 … 120.
    fn measured_package() -> WorldPackage {
        let mut pkg = forest_package();
        let key = TileKey { x: 0, z: 0 };
        // Land use 4 × 4 cells of 250 m: the south-east quarter meadow.
        let lu = pkg.landuse.as_mut().unwrap();
        let t = lu.tiles.get_mut(&key).unwrap();
        for r in 0..2 {
            for c in 2..4 {
                t.classes[r * 4 + c] = LandClass::Meadow;
            }
        }
        let n = 50usize; // 20 m cells
        let mut density = vec![0u8; n * n];
        let mut broadleaf = vec![crate::forest::NO_DATA; n * n];
        for r in 0..n {
            for c in 0..n {
                let i = r * n + c;
                let v = if c < 25 {
                    Some((90, 0))
                } else if r >= 25 {
                    Some((20, 100))
                } else if r == 5 {
                    Some((100, 100))
                } else {
                    None
                };
                if let Some((d, b)) = v {
                    density[i] = d;
                    broadleaf[i] = b;
                }
            }
        }
        pkg.look.forest = Some(crate::forest::ForestCover {
            cells: n as u32,
            sources: Vec::new(),
            tiles: BTreeMap::from([(key, ForestTile { density, broadleaf })]),
        });
        pkg
    }

    fn count_in(sites: &[TreeSite], x: (f32, f32), z: (f32, f32)) -> usize {
        sites
            .iter()
            .filter(|(p, _)| p[0] >= x.0 && p[0] < x.1 && p[2] >= z.0 && p[2] < z.1)
            .count()
    }

    #[test]
    fn density_sets_the_spacing_inside_the_outlines() {
        // The chance by cover: forests proportional (full at 80 %), with a
        // floor; open land the class's or more; no trees where the land
        // use has none.
        let f = tree_density(LandClass::Forest).0;
        assert_eq!(chance_with_density(LandClass::Forest, f, 80), f);
        assert!((chance_with_density(LandClass::Forest, f, 40) - f / 2.0).abs() < 1e-6);
        assert_eq!(
            chance_with_density(LandClass::Forest, f, 0),
            f * FOREST_FLOOR
        );
        assert_eq!(chance_with_density(LandClass::Forest, f, 100), MAX_CHANCE);
        let m = tree_density(LandClass::Meadow).0;
        assert_eq!(chance_with_density(LandClass::Meadow, m, 0), m);
        assert!((chance_with_density(LandClass::Meadow, m, 50) - 0.3).abs() < 1e-6);
        assert_eq!(chance_with_density(LandClass::Rock, 0.0, 100), 0.0);
        assert_eq!(chance_with_density(LandClass::Vineyard, 0.0, 90), 0.0);
        for d in 0..100u8 {
            assert!(
                chance_with_density(LandClass::Forest, f, d)
                    <= chance_with_density(LandClass::Forest, f, d + 1)
            );
        }

        let plain = forest_package();
        let pkg = measured_package();
        let key = TileKey { x: 0, z: 0 };
        let before = tree_sites(&plain, &plain.tiles[&key]);
        let after = tree_sites(&pkg, &pkg.tiles[&key]);
        // Dense conifers (90 %): a few more than before (0.95 vs 0.85).
        let (b, a) = (
            count_in(&before, (0.0, 500.0), (0.0, 1000.0)),
            count_in(&after, (0.0, 500.0), (0.0, 1000.0)),
        );
        assert!(a > b && (a as f32) < b as f32 * 1.2, "{b} -> {a}");
        // Open woodland (20 %): a quarter of the trees.
        let (b, a) = (
            count_in(&before, (500.0, 1000.0), (500.0, 1000.0)),
            count_in(&after, (500.0, 1000.0), (500.0, 1000.0)),
        );
        let ratio = a as f32 / b as f32;
        assert!((0.2..0.32).contains(&ratio), "{b} -> {a} ({ratio})");
        // The meadow: lone trees, but a row along the hedge (z 100 … 120).
        let hedge = count_in(&after, (500.0, 1000.0), (100.0, 120.0));
        let field = count_in(&after, (500.0, 1000.0), (200.0, 220.0));
        assert!(hedge > 60 && field < 10, "hedge {hedge}, field {field}");
        // Deterministic.
        assert_eq!(after, tree_sites(&pkg, &pkg.tiles[&key]));
    }

    #[test]
    fn the_measured_leaf_type_follows_the_broadleaf_share() {
        let pkg = measured_package();
        assert_eq!(
            measured_leaf(&pkg, 100.0, 700.0),
            Some(DominantLeaf::Coniferous)
        );
        assert_eq!(
            measured_leaf(&pkg, 700.0, 700.0),
            Some(DominantLeaf::Broadleaved)
        );
        // No trees measured (the open meadow): the fallback decides.
        assert_eq!(measured_leaf(&pkg, 700.0, 300.0), None);
        // Outside the tiles and without the section: none.
        assert_eq!(measured_leaf(&pkg, 1500.0, 300.0), None);
        assert_eq!(measured_leaf(&forest_package(), 100.0, 700.0), None);
        // A mixed cell gets both types by the share, the same each time.
        let mut n = 0;
        for i in 0..2000 {
            let (x, z) = (f64::from(i % 50) * 0.37, f64::from(i / 50) * 0.41);
            let a = leaf_of_share(30, x, z);
            assert_eq!(a, leaf_of_share(30, x, z));
            n += usize::from(a == DominantLeaf::Broadleaved);
        }
        assert!((500..700).contains(&n), "{n} of 2000 broadleaved at 30 %");
        assert_eq!(leaf_of_share(0, 1.0, 2.0), DominantLeaf::Coniferous);
        assert_eq!(leaf_of_share(100, 1.0, 2.0), DominantLeaf::Broadleaved);
    }

    #[test]
    fn stored_cells_follow_the_measured_density() {
        // The server's trunks (OBST) are the drawn trees with the density.
        let pkg = measured_package();
        let tile = &pkg.tiles[&TileKey { x: 0, z: 0 }];
        let drawn = tree_sites(&pkg, tile);
        let cells = tree_cells(&pkg, tile, |_| true).unwrap();
        let trunks = trunks_from_cells(tile.key, pkg.tile_size_m, &cells);
        assert_eq!(trunks.len(), drawn.len());
        for ((p, _), (q, _)) in trunks.iter().zip(&drawn) {
            assert!((p[0] - f64::from(q[0])).abs() < 1e-3 && (p[1] - f64::from(q[2])).abs() < 1e-3);
        }
    }

    #[test]
    fn stored_cells_give_back_the_drawn_trunks() {
        let pkg = forest_package();
        let tile = &pkg.tiles[&TileKey { x: 0, z: 0 }];
        let drawn = tree_sites(&pkg, tile);
        assert!(drawn.len() > 10_000, "{}", drawn.len());
        let cells = tree_cells(&pkg, tile, |_| true).unwrap();
        let trunks = trunks_from_cells(tile.key, pkg.tile_size_m, &cells);
        assert_eq!(trunks.len(), drawn.len());
        for ((p, r), (q, s)) in trunks.iter().zip(&drawn) {
            assert!((p[0] - f64::from(q[0])).abs() < 1e-3 && (p[1] - f64::from(q[2])).abs() < 1e-3);
            assert!((r - TRUNK_RADIUS_M * f64::from(*s)).abs() < 1e-9);
            // Forest trunks: 0.2–0.375 m.
            assert!((0.19..0.38).contains(r), "{r}");
        }
        // Only the kept ones.
        let half = tree_cells(&pkg, tile, |p| p[0] < 500.0).unwrap();
        let some = trunks_from_cells(tile.key, pkg.tile_size_m, &half);
        assert!(some.iter().all(|(p, _)| p[0] < 500.0) && some.len() < trunks.len());
    }
}
