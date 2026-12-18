//! What of the Earth is built (spec 4.7.5 *Coverage (E5)*, W3 (a)): the
//! state of each 1 km grid tile – **built** (a level-0 tile and its graph
//! block: rideable), **far-only** (only the far view's L1 / L2 / L3 from
//! the DEM and land cover, no roads), **sea** or **unknown** – behind one
//! small interface, [`Coverage`], so that what answers it can change
//! without its users changing:
//!
//! - **today** ([`RootCoverage`]): the tiles the grid root's square
//!   manifests list (the zones' level-0 tiles; a version's far-view tiles
//!   for far-only and sea);
//! - **later** (E4): the 2-bit coverage bitmaps per square manifest of an
//!   earth root, read by another implementation of the same trait.
//!
//! The users: the GPX import's cut at the edge of the built world
//! ([`crate::gpx_import::coverage_cut`]) and the far view beyond it. The
//! rider's U-turn at the edge ("End of the built world – not built yet",
//! [`crate::TurnReason::BuiltEdge`]) comes from the road graph itself – the
//! builder cut every road that leaves the built area at a region boundary
//! vertex ([`crate::network::RoadNetwork::at_built_edge`]) – so the server
//! and every client decide it alike without the coverage.
//!
//! Pure and wasm-safe.

use std::collections::BTreeSet;

use crate::geo::UtmZone;
use crate::grid::files::ZoneEntry;
use crate::grid::{GridTile, zones_for};
use crate::lod::LodName;
use crate::lod::index::LodEntry;

/// The state of a 1 km tile (spec 4.7.5: two bits per tile), best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CoverageState {
    /// A level-0 tile and its graph block: riders ride there.
    Built,
    /// The far view only (L1 / L2 / L3 from SRTM / GLO-30 and WorldCover):
    /// mountains in the distance, no roads.
    FarOnly,
    /// The sea plane.
    Sea,
    /// Nothing known (outside every DEM, or outside what the source lists).
    Unknown,
}

impl CoverageState {
    /// Its two bits in a coverage bitmap (E4): 0 unknown, 1 sea,
    /// 2 far-only, 3 built.
    pub fn bits(self) -> u8 {
        match self {
            Self::Unknown => 0,
            Self::Sea => 1,
            Self::FarOnly => 2,
            Self::Built => 3,
        }
    }

    pub fn from_bits(b: u8) -> Self {
        match b & 3 {
            3 => Self::Built,
            2 => Self::FarOnly,
            1 => Self::Sea,
            _ => Self::Unknown,
        }
    }
}

/// What of the world is built (see the module).
pub trait Coverage: Send + Sync + std::fmt::Debug {
    /// The state of grid tile `tile`.
    fn state(&self, tile: GridTile) -> CoverageState;

    /// The state at latitude / longitude: the tile of the zone that owns
    /// the point, else of a zone whose overlap band holds it (spec 4.7.4
    /// *Projection zones*); the best state of those.
    fn state_at(&self, lat: f64, lon: f64) -> CoverageState {
        zones_for(lat, lon)
            .into_iter()
            .map(|z| self.state(tile_at(z, lat, lon)))
            .min()
            .unwrap_or(CoverageState::Unknown)
    }

    /// Whether riders ride at latitude / longitude.
    fn built_at(&self, lat: f64, lon: f64) -> bool {
        self.state_at(lat, lon) == CoverageState::Built
    }
}

/// The grid tile of `zone` holding latitude / longitude.
pub fn tile_at(zone: UtmZone, lat: f64, lon: f64) -> GridTile {
    let (e, n) = zone.forward(lat, lon);
    GridTile {
        zone,
        e_km: (e / crate::grid::TILE_M).floor() as i32,
        n_km: (n / crate::grid::TILE_M).floor() as i32,
    }
}

/// Today's coverage: the level-0 tiles of a grid version's zones (what
/// its square manifests list) are built; the far view's tiles that are
/// not are far-only (sea where the far tile is marked as sea).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RootCoverage {
    built: BTreeSet<GridTile>,
    /// L1 / L2 / L3 tiles of the far view (any level), and those with sea.
    far: BTreeSet<LodName>,
    sea: BTreeSet<LodName>,
}

impl RootCoverage {
    /// The coverage of `zones` (a grid version's, as its index or its
    /// root's checked manifests give them).
    pub fn of_zones<'a>(zones: impl IntoIterator<Item = &'a ZoneEntry>) -> Self {
        let mut c = Self::default();
        for z in zones {
            c.built
                .extend(z.tiles.iter().filter_map(|t| GridTile::parse(&t.name)));
        }
        c
    }

    /// The level-0 tiles `tiles` are built (tests, a made-up world).
    pub fn of_tiles(tiles: impl IntoIterator<Item = GridTile>) -> Self {
        Self {
            built: tiles.into_iter().collect(),
            ..Self::default()
        }
    }

    /// Adds the far view's tiles (a version's pyramid): beyond the
    /// built tiles they are far-only, or sea.
    pub fn with_far_view<'a>(mut self, lod: impl IntoIterator<Item = &'a LodEntry>) -> Self {
        for e in lod {
            if let Some(n) = LodName::parse(&e.name) {
                self.far.insert(n);
                if e.sea {
                    self.sea.insert(n);
                }
            }
        }
        self
    }

    /// How many level-0 tiles are built.
    pub fn built_tiles(&self) -> usize {
        self.built.len()
    }
}

impl Coverage for RootCoverage {
    fn state(&self, tile: GridTile) -> CoverageState {
        if self.built.contains(&tile) {
            return CoverageState::Built;
        }
        // The finest far tile over it decides far-only or sea.
        for level in crate::lod::Level::ALL {
            let k = level.size_km();
            let n = LodName {
                level,
                zone: tile.zone,
                e_km: tile.e_km.div_euclid(k) * k,
                n_km: tile.n_km.div_euclid(k) * k,
            };
            if self.far.contains(&n) {
                return if self.sea.contains(&n) {
                    CoverageState::Sea
                } else {
                    CoverageState::FarOnly
                };
            }
        }
        CoverageState::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone() -> UtmZone {
        UtmZone::parse("32N").unwrap()
    }

    #[test]
    fn the_root_s_tiles_are_built_its_far_view_far_only_the_rest_unknown() {
        let z = zone();
        let t = |e_km, n_km| GridTile {
            zone: z,
            e_km,
            n_km,
        };
        let entry = |name: &str, sea: bool| LodEntry {
            name: name.into(),
            path: String::new(),
            size: 0,
            sha256: crate::manifest::Hex([0; 32]),
            from: "dem".into(),
            sea,
        };
        let far = [
            entry("L1/32N/456/5424", false),
            entry("L2/32N/448/5408", true),
        ];
        let c = RootCoverage::of_tiles([t(456, 5427), t(457, 5427)]).with_far_view(&far);
        assert_eq!(c.state(t(456, 5427)), CoverageState::Built);
        assert_eq!(c.state(t(458, 5427)), CoverageState::FarOnly);
        assert_eq!(c.state(t(450, 5410)), CoverageState::Sea);
        assert_eq!(c.state(t(500, 5427)), CoverageState::Unknown);
        // By latitude / longitude: the tile's centre is built.
        let (lat, lon) = z.inverse(456_500.0, 5_427_500.0);
        assert!(c.built_at(lat, lon));
        let (lat, lon) = z.inverse(458_500.0, 5_427_500.0);
        assert!(!c.built_at(lat, lon));
        assert_eq!(c.state_at(lat, lon), CoverageState::FarOnly);
    }

    #[test]
    fn states_have_two_bits_each() {
        for s in [
            CoverageState::Built,
            CoverageState::FarOnly,
            CoverageState::Sea,
            CoverageState::Unknown,
        ] {
            assert_eq!(CoverageState::from_bits(s.bits()), s);
        }
    }
}
