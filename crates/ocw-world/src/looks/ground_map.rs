//! The colour of the ground per land-use cell: the class colour with the
//! season, the field's crop, the alpine ground, rock on slopes, the canopy
//! over a forest and the satellite colour (spec 4.6, 14 Phase 8 T2 / T3,
//! Phase 9 S8). The renderer's colour maps are made of it, and the light
//! geometry ([`crate::light`]) takes the ground's reflectance from it.

use std::borrow::Cow;
use std::collections::HashMap;

use ocw_sky::season::SeasonDay;

use super::season::CanopyTones;
use crate::flora::FloraRegion;
use crate::forest::ForestTile;
use crate::landuse::{LandClass, LandUseTile};
use crate::package::{Tile, TileKey, WorldPackage};

/// Ground colour of a land class (sRGB).
pub fn land_colour(class: LandClass) -> [f32; 3] {
    match class {
        LandClass::Default => [0.36, 0.53, 0.26],
        LandClass::Meadow => [0.40, 0.58, 0.27],
        LandClass::Farmland => [0.56, 0.59, 0.31],
        LandClass::Forest => [0.21, 0.33, 0.16],
        LandClass::Orchard => [0.38, 0.52, 0.25],
        LandClass::Vineyard => [0.50, 0.50, 0.30],
        LandClass::Residential => [0.43, 0.52, 0.34],
        LandClass::Commercial => [0.56, 0.55, 0.52],
        LandClass::Industrial => [0.52, 0.51, 0.49],
        LandClass::Park => [0.32, 0.56, 0.24],
        LandClass::Water => [0.20, 0.33, 0.40],
        LandClass::Wetland => [0.36, 0.46, 0.31],
        LandClass::Rock => [0.52, 0.50, 0.47],
        LandClass::Scree => [0.62, 0.60, 0.56],
        LandClass::Glacier => [0.88, 0.92, 0.95],
        LandClass::Bare => [0.66, 0.60, 0.48],
        LandClass::Scrub => [0.31, 0.43, 0.22],
    }
}

const ROCK: [f32; 3] = [0.5, 0.48, 0.44];

/// The bed of the lakes and rivers as ground (sRGB): silt and gravel, as the
/// water's shader shows it through shallow water. Never the water's own blue
/// ([`land_colour`], for maps and the far view, which draw no water over it):
/// the colour map is blended between its cells, and the shore of every
/// water would be painted blue beside it. Away from the shore it is
/// [`OPEN_WATER`].
pub const WATER_BED: [f32; 3] = [0.36, 0.35, 0.28];

/// A cell is looked at in so many places per side for water drawn over it.
const WET_SPOTS: usize = 3;

/// The land classes of a tile as the ground is drawn in: a cell the map
/// has as water that shows none – its pond dried up beside a lower road, the
/// bank of a canal rises through it, the course of a river lies beside its
/// mapped area – takes the class of the nearest land. Cells with water over
/// them keep theirs, and so does the bed of a river whose ribbon is narrower
/// than its mapped area ([`Water::wet`]).
pub fn ground_classes<'a>(
    pkg: &WorldPackage,
    tile: &Tile,
    lu: &'a LandUseTile,
    cells: u32,
) -> Cow<'a, [LandClass]> {
    ground_and_water(pkg, tile, lu, cells).0
}

/// [`ground_classes`], and [`Water::open`] (empty: none).
fn ground_and_water<'a>(
    pkg: &WorldPackage,
    tile: &Tile,
    lu: &'a LandUseTile,
    cells: u32,
) -> (Cow<'a, [LandClass]>, Vec<f32>) {
    let n = cells as usize;
    let water: Vec<usize> = (0..lu.classes.len().min(n * n))
        .filter(|&i| lu.classes[i] == LandClass::Water)
        .collect();
    if water.is_empty() {
        return (Cow::Borrowed(&lu.classes), Vec::new());
    }
    let Water { wet, open } = Water::of(pkg, tile, lu, n);
    let mut dry: Vec<usize> = water.into_iter().filter(|&i| !wet[i]).collect();
    if dry.is_empty() {
        return (Cow::Borrowed(&lu.classes), open);
    }
    // Ring by ring from the land inwards, over what is under water too.
    let mut land: Vec<Option<LandClass>> = (lu.classes.iter())
        .map(|c| (*c != LandClass::Water).then_some(*c))
        .collect();
    let mut ring: Vec<usize> = (0..land.len()).filter(|&i| land[i].is_some()).collect();
    let mut out = lu.classes.clone();
    while !dry.is_empty() && !ring.is_empty() {
        let mut next = Vec::new();
        for i in ring {
            let (c, r) = (i % n, i / n);
            let beside = [
                (c > 0).then(|| i - 1),
                (c + 1 < n).then(|| i + 1),
                (r > 0).then(|| i - n),
                (r + 1 < n).then(|| i + n),
            ];
            for j in beside.into_iter().flatten() {
                if land.get(j) == Some(&None) {
                    land[j] = land[i];
                    next.push(j);
                }
            }
        }
        dry.retain(|&i| match land[i] {
            Some(c) => {
                out[i] = c;
                false
            }
            None => true,
        });
        ring = next;
    }
    (Cow::Owned(out), open)
}

/// The bed of a river lies this far over the river's surface at most (m).
const RIVER_BED_M: f64 = 1.0;
/// The ground under open water (sRGB): the water's colour with a little of
/// its bed in it. Shallow water is clear; over a bed of gravel a whole river
/// looked like sand (the Gran Valira in Andorra, 2026-12-29).
const OPEN_WATER: [f32; 3] = [0.22, 0.34, 0.39];

/// Where a tile's water cells show water.
struct Water {
    /// Water is drawn over the cell, or it is the bed of a river: the map has
    /// the whole river as water, and the ribbon drawn along its middle is
    /// narrower. The ground there lies little higher than the ribbon, which
    /// lies on the ground where that is over the river's level, and no farther
    /// beside it than the ribbon is wide.
    wet: Vec<bool>,
    /// How much of [`OPEN_WATER`] the cell shows: all where the cells beside
    /// it are wet too, half in the next one towards the shore. (Colours run
    /// over into the next cell, and dry ground was blue round every shore.)
    open: Vec<f32>,
}

impl Water {
    /// Which of a tile's water cells (`n` per side) show water: the lakes' and
    /// rivers' areas on its grid, and the rivers' and streams' ribbons. Each
    /// ribbon marks the cells under it: asking for every cell which ribbons run
    /// there took seconds on a coast with many streams (Tenerife, 2026-12-29).
    fn of(pkg: &WorldPackage, tile: &Tile, lu: &LandUseTile, n: usize) -> Self {
        let water = |i: usize| lu.classes.get(i) == Some(&LandClass::Water);
        // The places a cell is looked at in, in cells from the tile's corner.
        let spots = |i: usize| {
            let at = |c: usize, k: usize| c as f64 + (k as f64 + 0.5) / WET_SPOTS as f64;
            (0..WET_SPOTS * WET_SPOTS)
                .map(move |s| [at(i % n, s % WET_SPOTS), at(i / n, s / WET_SPOTS)])
        };
        let mut wet = vec![false; n * n];
        let m = pkg.samples as usize;
        let mut level = vec![f32::NAN; m * m];
        for &(i, l) in &lu.water {
            if let Some(v) = level.get_mut(i as usize) {
                *v = l;
            }
        }
        if tile.heights.len() == level.len() && !lu.water.is_empty() {
            let last = m - 1;
            let per_cell = last as f64 / n as f64;
            let over = |q: [f64; 2]| {
                let [x, z] = q.map(|v| (v * per_cell).clamp(0.0, last as f64));
                let (i, k) = ((x as usize).min(last - 1), (z as usize).min(last - 1));
                let (tx, tz) = ((x - i as f64) as f32, (z - k as f64) as f32);
                let mix = |v: &[f32]| {
                    let row = |k: usize| v[k * m + i] * (1.0 - tx) + v[k * m + i + 1] * tx;
                    row(k) * (1.0 - tz) + row(k + 1) * tz
                };
                // (Without a level at one of the corners no water: NaN.)
                mix(&level) > mix(&tile.heights)
            };
            for i in (0..n * n).filter(|&i| water(i)) {
                wet[i] = spots(i).any(over);
            }
        }
        // The ribbons' heights in the cells they run over.
        let mut river_y = vec![f64::NAN; n * n];
        // How far (cells) a river's bed may lie beside its ribbon.
        let mut reach = vec![0.0; n * n];
        let size = f64::from(pkg.tile_size_m);
        let (o, cells) = (tile.key.origin(size), n as f64 / size);
        let lines = pkg.look.water_lines.as_ref();
        let pieces = (lines.and_then(|w| w.tiles.get(&tile.key)).into_iter())
            .flatten()
            .flat_map(|l| l.points.windows(2));
        for w in pieces {
            let y = [w[0][1], w[1][1]].map(f64::from);
            // From, to and half their widths, in cells.
            let [a, b] = [w[0], w[1]].map(|p| {
                let [x, _, z, wide] = p.map(f64::from);
                [(x - o[0]) * cells, (z - o[1]) * cells, wide / 2.0 * cells]
            });
            let d = [b[0] - a[0], b[1] - a[1]];
            let l2 = (d[0] * d[0] + d[1] * d[1]).max(1e-18);
            // How far along the piece `q` lies, if it lies under it.
            let under = |q: [f64; 2]| {
                let t = (((q[0] - a[0]) * d[0] + (q[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0);
                let off = (a[0] + d[0] * t - q[0]).hypot(a[1] + d[1] * t - q[1]);
                (off < a[2] + (b[2] - a[2]) * t).then_some(t)
            };
            let r = a[2].max(b[2]);
            let span = |k: usize| {
                let from = (a[k].min(b[k]) - r).floor().max(0.0) as usize;
                let to = (a[k].max(b[k]) + r).ceil().clamp(0.0, n as f64) as usize;
                from..to.max(from)
            };
            for r in span(1) {
                for i in span(0).map(|c| r * n + c) {
                    if water(i)
                        && river_y[i].is_nan()
                        && let Some(t) = spots(i).find_map(under)
                    {
                        wet[i] = true;
                        reach[i] = 2.0 * (a[2] + (b[2] - a[2]) * t) + 1.0;
                        let at = [0, 1].map(|k| o[k] + (a[k] + d[k] * t) / cells);
                        let bed = pkg.height(at[0], at[1]).unwrap_or(f64::NEG_INFINITY);
                        river_y[i] = (y[0] + (y[1] - y[0]) * t).max(bed);
                    }
                }
            }
        }
        // From under the ribbon out to the edge of the mapped area.
        let beside = |i: usize| {
            let (c, r) = (i % n, i / n);
            let all = [
                (c > 0).then(|| i - 1),
                (c + 1 < n).then(|| i + 1),
                (r > 0).then(|| i.wrapping_sub(n)),
                (r + 1 < n).then(|| i + n),
            ];
            all.into_iter().flatten()
        };
        let mut river = vec![false; n * n];
        let mut ring: std::collections::VecDeque<usize> =
            (0..n * n).filter(|&i| !river_y[i].is_nan()).collect();
        while let Some(i) = ring.pop_front() {
            let at = [i % n, i / n].map(|k| (k as f64 + 0.5) / cells);
            let up = pkg.height(o[0] + at[0], o[1] + at[1]);
            if river[i] || up.is_none_or(|h| h > river_y[i] + RIVER_BED_M) {
                continue;
            }
            river[i] = true;
            for j in beside(i).filter(|&j| water(j)) {
                if river_y[j].is_nan() && reach[i] >= 1.0 {
                    river_y[j] = river_y[i];
                    reach[j] = reach[i] - 1.0;
                    ring.push_back(j);
                }
            }
        }
        // Open water: water or a river's bed on every side too.
        let is = |i: usize| wet[i] || river[i];
        let all = |i: usize| is(i) && beside(i).all(is);
        let open = (0..n * n)
            .map(|i| match i {
                _ if all(i) => 1.0,
                _ if is(i) && beside(i).any(all) => 0.5,
                _ => 0.0,
            })
            .collect();
        for (wet, river) in wet.iter_mut().zip(river) {
            *wet |= river;
        }
        Self { wet, open }
    }
}

/// How much of the canopy colour lies over a forest cell of the colour map
/// (the ground between the far trees and beyond their range: forest, not
/// litter; the far terrain takes all of it).
pub const COLOUR_MAP_CANOPY: f32 = 0.6;

/// A tile's seasonal satellite map (spec §14 Phase 8 T3): the decoded
/// maps of the package's `SEAS` section blended by `weights`.
pub struct SatelliteMap {
    /// Cells per side.
    pub cells: u32,
    /// `cells²` sRGB, row-major along +z.
    pub rgb: Vec<[u8; 3]>,
}

impl SatelliteMap {
    /// The tile's map at the season `weights`, if the package has one.
    pub fn of_tile(pkg: &WorldPackage, key: TileKey, weights: &[(usize, f32)]) -> Option<Self> {
        let s = pkg.look.seasons.as_ref()?;
        let maps: Vec<(Vec<[u8; 3]>, f32)> = weights
            .iter()
            .map(|&(i, w)| s.map(key, i).map(|m| (m, w)))
            .collect::<Option<_>>()?;
        Some(Self {
            cells: s.cells,
            rgb: super::region_look::blend_maps(&maps)?,
        })
    }

    /// Bilinear colour at a fraction (u, v) of the tile (0 … 1).
    pub fn at(&self, u: f64, v: f64) -> [u8; 3] {
        let n = self.cells as usize;
        let fx = (u * n as f64 - 0.5).clamp(0.0, (n - 1) as f64);
        let fy = (v * n as f64 - 0.5).clamp(0.0, (n - 1) as f64);
        let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(n - 1), (y0 + 1).min(n - 1));
        let (tx, ty) = (fx - x0 as f64, fy - y0 as f64);
        let p = |x: usize, y: usize| self.rgb[y * n + x].map(f64::from);
        let (a, b, c, d) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
        std::array::from_fn(|k| {
            let top = a[k] + (b[k] - a[k]) * tx;
            let bot = c[k] + (d[k] - c[k]) * tx;
            (top + (bot - top) * ty).round() as u8
        })
    }
}

/// The ground colours of one tile, cell by cell.
pub struct GroundColours<'a> {
    pkg: &'a WorldPackage,
    tile: &'a Tile,
    /// The classes the ground is drawn in ([`ground_classes`]).
    classes: Cow<'a, [LandClass]>,
    /// How far each cell lies under open water ([`Water::open`]).
    open: Vec<f32>,
    cells: u32,
    palette: Option<&'a [[f32; 3]]>,
    satellite: Option<&'a SatelliteMap>,
    season: Option<&'a SeasonDay>,
    tree_line: f64,
    forest: Option<(&'a ForestTile, u32)>,
    conifers: [f32; 3],
    tones: HashMap<i64, CanopyTones>,
    canopy: bool,
}

impl<'a> GroundColours<'a> {
    /// The colours of `tile`: class colours of `palette` (sRGB by class
    /// code; `None`: [`land_colour`]), the tile's satellite map and the
    /// season of the date.
    pub fn new(
        pkg: &'a WorldPackage,
        tile: &'a Tile,
        lu: &'a LandUseTile,
        cells: u32,
        palette: Option<&'a [[f32; 3]]>,
        satellite: Option<&'a SatelliteMap>,
        season: Option<&'a SeasonDay>,
    ) -> Self {
        // The alpine ground above the region's tree line and the measured
        // forest's canopy (v6.58), as the far terrain draws them.
        let region = FloraRegion::at(pkg.origin.0, pkg.origin.1);
        let (classes, open) = ground_and_water(pkg, tile, lu, cells);
        Self {
            pkg,
            tile,
            classes,
            open,
            cells,
            palette,
            satellite,
            season,
            tree_line: region.tree_line_m(),
            forest: crate::trees::tile_forest(pkg, tile.key),
            conifers: super::plants::far_conifers(region),
            tones: HashMap::new(),
            canopy: true,
        }
    }

    /// The ground alone, without the canopy the colour map lays over the
    /// forests (the light geometry has the crowns themselves).
    pub fn without_canopy(mut self) -> Self {
        self.canopy = false;
        self
    }

    /// The colour of cell (column `c`, row `r`) in sRGB, and the share of
    /// summer crops of its field in the alpha (255: unknown).
    pub fn cell(&mut self, c: usize, r: usize) -> ([f32; 3], u8) {
        let (rgb, crop, _) = self.cell_with_cover(c, r);
        (rgb, crop)
    }

    /// The same colour and crop byte with the visible fraction of crowns
    /// above this cell. Reuse the measured density and rock slope already
    /// sampled here. Water, bare rock and glaciers do not acquire a canopy.
    pub fn cell_with_cover(&mut self, c: usize, r: usize) -> ([f32; 3], u8, f32) {
        let Self {
            pkg,
            tile,
            ref classes,
            ref open,
            cells,
            palette,
            satellite,
            season,
            tree_line,
            forest,
            conifers,
            ref mut tones,
            canopy,
        } = *self;
        let n = cells as usize;
        let size = f64::from(pkg.tile_size_m);
        let o = tile.key.origin(size);
        let cs = size / f64::from(cells);
        let class = classes[r * n + c];
        let (x, z) = (o[0] + (c as f64 + 0.5) * cs, o[1] + (r as f64 + 0.5) * cs);
        let slope = match (
            pkg.height(x - 2.0, z),
            pkg.height(x + 2.0, z),
            pkg.height(x, z - 2.0),
            pkg.height(x, z + 2.0),
        ) {
            (Some(a), Some(b), Some(d), Some(e)) => {
                (((b - a) / 4.0).powi(2) + ((e - d) / 4.0).powi(2)).sqrt() as f32
            }
            _ => 0.0,
        };
        if class == LandClass::Water {
            let open = open.get(r * n + c).copied().unwrap_or(0.0);
            let mix = |k: usize| WATER_BED[k] + (OPEN_WATER[k] - WATER_BED[k]) * open;
            return (std::array::from_fn(mix), u8::MAX, 0.0);
        }
        let flat = |c: LandClass| {
            super::region_look::stone_grey(
                c,
                palette
                    .and_then(|p| p.get(c as usize).copied())
                    .unwrap_or_else(|| land_colour(c)),
            )
        };
        let mut colour = flat(class);
        // The field's crop (section VEGE, spec §14 Phase 8 T8): its own
        // calendar instead of the region's mix, its share of summer
        // crops in the alpha for the terrain shader (255: unknown, the
        // shader's noise patches).
        let crop = pkg
            .look
            .vegetation
            .as_ref()
            .map(|v| v.at(size, x, z).0)
            .unwrap_or_default();
        let summer = crop
            .arable()
            .then(|| if crop.summer_crop() { 1.0 } else { 0.0 });
        if let (Some(day), Some(y)) = (season, pkg.height(x, z)) {
            colour = match summer {
                Some(m) => super::season::ground_colour_with(class, colour, y, day, m, tree_line),
                None => super::season::ground_colour(class, colour, y, day, tree_line),
            };
        }
        colour = super::season::plantation_ground(crop, colour);
        let alt = pkg.height(x, z);
        let alpine = alt.map_or(0.0, |h| super::ground::alpine_share(h, tree_line));
        if super::ground::turns_alpine(class) && alpine > 0.0 {
            let stone = super::region_look::alpine_stone(flat);
            let k = alpine * super::ground::ALPINE_STONE;
            colour = std::array::from_fn(|j| colour[j] + (stone[j] - colour[j]) * k);
        }
        let alpha = summer.map_or(255u8, |m| (m * 250.0f32).round() as u8);
        let mut trees = 0.0;
        if class != LandClass::Glacier {
            let rock = palette.map_or(ROCK, |_| flat(LandClass::Rock));
            let t = match palette {
                // As the shader turns steep ground into rock.
                Some(_) => super::ground::rock_weight_under(
                    slope,
                    super::ground::class_weights(class)[super::ground::FOREST_FLOOR],
                ),
                None => ((slope - 0.6) / 0.4).clamp(0.0, 1.0),
            };
            colour = std::array::from_fn(|j| colour[j] + (rock[j] - colour[j]) * t);
            // The canopy over the forest floor (the ground beyond the
            // trees' range is forest, not litter).
            let measured = forest.and_then(|(f, fc)| f.at(tile.key, size, fc, x, z));
            trees =
                super::season::measured_tree_cover(class, measured.map(|m| m.density)) * (1.0 - t);
            let cover = trees * COLOUR_MAP_CANOPY;
            if cover > 0.0 && canopy {
                let canopy = match (season, alt) {
                    (Some(day), Some(h)) => {
                        let band = (h / 50.0).round() as i64;
                        tones
                            .entry(band)
                            .or_insert_with(|| {
                                super::season::CanopyTones::new(conifers, band as f64 * 50.0, day)
                            })
                            .at(measured
                                .and_then(|m| m.broadleaf)
                                .map(|b| f32::from(b) / 100.0))
                    }
                    _ => conifers,
                };
                colour = std::array::from_fn(|j| colour[j] + (canopy[j] - colour[j]) * cover);
            }
        }
        if let Some(sat) = satellite {
            let (u, v) = ((c as f64 + 0.5) / n as f64, (r as f64 + 0.5) / n as f64);
            let russet = match (season, alt) {
                (Some(day), Some(h)) if super::ground::turns_alpine(class) => {
                    super::season::russet_amount(day, h, tree_line)
                }
                _ => 0.0,
            };
            colour =
                super::region_look::far_colour_alpine(colour, Some(sat.at(u, v)), alpine, russet);
        }
        (colour, alpha, trees)
    }
}
