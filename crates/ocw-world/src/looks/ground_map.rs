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
/// water would be painted blue beside it.
pub const WATER_BED: [f32; 3] = [0.36, 0.35, 0.28];

/// A cell is looked at in so many places per side for water drawn over it.
const WET_SPOTS: usize = 3;

/// The land classes of a tile as the ground is drawn in: a cell the map
/// has as water that shows none – its pond dried up beside a lower road, the
/// bank of a canal rises through it, the course of a river lies beside its
/// mapped area – takes the class of the nearest land. Cells with water over
/// them keep theirs.
pub fn ground_classes<'a>(
    pkg: &WorldPackage,
    tile: &Tile,
    lu: &'a LandUseTile,
    cells: u32,
) -> Cow<'a, [LandClass]> {
    let n = cells as usize;
    let water: Vec<usize> = (0..lu.classes.len().min(n * n))
        .filter(|&i| lu.classes[i] == LandClass::Water)
        .collect();
    if water.is_empty() {
        return Cow::Borrowed(&lu.classes);
    }
    let wet = Wet::new(pkg, tile, lu);
    let step = 1.0 / n as f64;
    let mut dry: Vec<usize> = (water.into_iter())
        .filter(|&i| {
            let at = |c: usize, k: usize| (c as f64 + (k as f64 + 0.5) / WET_SPOTS as f64) * step;
            !(0..WET_SPOTS).any(|a| (0..WET_SPOTS).any(|b| wet.at([at(i % n, a), at(i / n, b)])))
        })
        .collect();
    if dry.is_empty() {
        return Cow::Borrowed(&lu.classes);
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
    Cow::Owned(out)
}

/// Where water is drawn on a tile: the lakes' and rivers' areas on its grid
/// and the rivers' and streams' ribbons.
struct Wet<'a> {
    heights: &'a [f32],
    level: Vec<f32>,
    /// Vertices per side.
    n: usize,
    /// The ribbons' pieces: from, to (fractions of the tile) and half their
    /// widths.
    ribbons: Vec<[[f64; 3]; 2]>,
}

impl<'a> Wet<'a> {
    fn new(pkg: &WorldPackage, tile: &'a Tile, lu: &LandUseTile) -> Self {
        let n = pkg.samples as usize;
        let mut level = vec![f32::NAN; n * n];
        for &(i, l) in &lu.water {
            if let Some(v) = level.get_mut(i as usize) {
                *v = l;
            }
        }
        let size = f64::from(pkg.tile_size_m);
        let o = tile.key.origin(size);
        let lines = pkg.look.water_lines.as_ref();
        let ribbons = lines
            .and_then(|w| w.tiles.get(&tile.key))
            .into_iter()
            .flatten()
            .flat_map(|l| l.points.windows(2))
            .map(|w| {
                [w[0], w[1]].map(|p| {
                    let [x, _, z, wide] = p.map(f64::from);
                    [(x - o[0]) / size, (z - o[1]) / size, wide / 2.0 / size]
                })
            })
            .collect();
        Self {
            heights: &tile.heights,
            level,
            n,
            ribbons,
        }
    }

    /// Whether water shows at `q` (fractions of the tile, 0 … 1).
    fn at(&self, q: [f64; 2]) -> bool {
        let last = self.n - 1;
        let [x, z] = q.map(|v| (v * last as f64).clamp(0.0, last as f64));
        let (i, k) = ((x as usize).min(last - 1), (z as usize).min(last - 1));
        let (tx, tz) = ((x - i as f64) as f32, (z - k as f64) as f32);
        let mix = |v: &[f32]| {
            let row = |k: usize| v[k * self.n + i] * (1.0 - tx) + v[k * self.n + i + 1] * tx;
            row(k) * (1.0 - tz) + row(k + 1) * tz
        };
        // (Without a level at one of the corners no water: NaN.)
        if self.heights.len() == self.level.len() && mix(&self.level) > mix(self.heights) {
            return true;
        }
        self.ribbons.iter().any(|[a, b]| {
            let d = [b[0] - a[0], b[1] - a[1]];
            let l2 = (d[0] * d[0] + d[1] * d[1]).max(1e-18);
            let t = (((q[0] - a[0]) * d[0] + (q[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0);
            let off = (a[0] + d[0] * t - q[0]).hypot(a[1] + d[1] * t - q[1]);
            off < a[2] + (b[2] - a[2]) * t
        })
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
        Self {
            pkg,
            tile,
            classes: ground_classes(pkg, tile, lu, cells),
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
        let Self {
            pkg,
            tile,
            ref classes,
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
            return (WATER_BED, u8::MAX);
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
            let cover = super::season::measured_tree_cover(class, measured.map(|m| m.density))
                * (1.0 - t)
                * COLOUR_MAP_CANOPY;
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
        (colour, alpha)
    }
}
