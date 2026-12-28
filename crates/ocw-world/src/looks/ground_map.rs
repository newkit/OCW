//! The colour of the ground per land-use cell: the class colour with the
//! season, the field's crop, the alpine ground, rock on slopes, the canopy
//! over a forest and the satellite colour (spec 4.6, 14 Phase 8 T2 / T3,
//! Phase 9 S8). The renderer's colour maps are made of it, and the light
//! geometry ([`crate::light`]) takes the ground's reflectance from it.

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
    lu: &'a LandUseTile,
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
            lu,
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
            lu,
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
        let class = lu.classes[r * n + c];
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
        if !matches!(class, LandClass::Water | LandClass::Glacier) {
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
        if let Some(sat) = satellite
            && class != LandClass::Water
        {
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
