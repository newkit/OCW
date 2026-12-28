//! The global tile grid (spec 4.7.4 *Streaming*, milestone S-3a): 1 km
//! tiles and graph blocks on the kilometre lines of a UTM zone, named by
//! their zone and the kilometre of their south-west corner – 8 × 8 km
//! (`OCWBLK03`, spec 4.7.5 E1) and, read until the old grids are gone,
//! 16 × 16 km (`OCWBLK02`); a block's name carries its size.
//!
//! - **Tile** `32N/456/5427`: zone 32 north, easting 456 km, northing
//!   5,427 km – the square E 456 – 457 km, N 5,427 – 5,428 km, the same
//!   square as the official DEM's kilometre tile. [`GridTile`].
//! - **Graph block** `32N/448/5424/16`: the 16 × 16 km square from E 448 km,
//!   N 5,424 km (both multiples of 16), holding the road graph of its area
//!   cut at its border and what is package-wide today and belongs to its
//!   area – places, landmarks, junction rules, traffic, the routes that
//!   start in it ([`cut`]). [`GridBlock`].
//! - **Zones:** a tile belongs to the zone of its centre ([`GridTile::owner_zone`]);
//!   the tiles of a 2 km band beyond a zone's border are built in that zone
//!   too ([`OVERLAP_M`], [`zones_for`]), an overlap like the margins at
//!   package borders, and a client uses the tile of the zone that owns it
//!   ([`choose_zone`]). Between zones the metres map by a
//!   [`crate::world_set::Frame`] with a rotation.
//! - **In a package's metres:** a UTM package's false origin lies on whole
//!   kilometres (spec 4.7.3 KP), so its [`TileKey`]s are grid tiles:
//!   [`GridTile::of_key`] and [`GridTile::key_in`].
//!
//! The files of a version (the `.ocwtile` of each tile, the `.ocwblock` of
//! each block, the version index) are in [`files`]; cutting a package on
//! the grid in [`cut`]; joining blocks back into a package's base in
//! [`assemble`]. Pure: no files, threads or clocks (spec 3.5).

pub mod assemble;
pub mod cut;
pub mod earth;
pub mod feed;
pub mod files;
pub mod format;
pub mod keyed;
pub mod names;
pub mod part;
pub mod pieces;
mod refit;
pub mod root;
pub mod routes;
#[cfg(test)]
mod tests;

use crate::geo::{UtmFrame, UtmZone};
use crate::package::TileKey;

/// What a grid world's id may be made of (spec 4.7.4 *The world id of a
/// grid*): its zone ("32N"), the zone's world name ("Black Forest
/// (north)"), the version ("2026.12.14") and the signed root's SHA-256
/// (hex; `None` for an unsigned `grid.json`).
#[derive(Debug, Clone, Copy)]
pub struct GridWorldName<'a> {
    pub zone: &'a str,
    pub name: &'a str,
    pub version: &'a str,
    pub root_sha256: Option<&'a str>,
}

/// The id both apps, the game server and `world-builder route-index` name
/// a grid world by – the `world` of a route library entry, the package id
/// of a ride on the grid (spec 4.7.4 *The world id of a grid*, open question
/// Q14). Built as the open question's proposal: the zone and the area's
/// name, `grid/32n/black-forest-north` – the same for every version of an
/// area, different for two areas of one zone. Changing what the id is made
/// of is this one function.
pub fn world_id(w: &GridWorldName) -> String {
    format!(
        "grid/{}/{}",
        w.zone.to_ascii_lowercase(),
        routes::slug(w.name)
    )
}

/// The ids a grid world of `zone` had before [`world_id`] (spec 4.7.4,
/// v9.97): the desktop's `grid/32n` and the browser's `local/grid-32n`.
/// Routes saved under them are still read (for any world of the zone).
pub fn legacy_world_ids(zone: &str) -> [String; 2] {
    let z = zone.to_ascii_lowercase();
    [format!("grid/{z}"), format!("local/grid-{z}")]
}

/// The zone a grid world's id names ("32N"): `grid/32n`, `grid/32n/…` or
/// the browser's former `local/grid-32n`; `None` for any other id.
pub fn world_id_zone(id: &str) -> Option<String> {
    let z = match id.strip_prefix("grid/") {
        Some(rest) => rest.split('/').next()?,
        None => id.strip_prefix("local/grid-")?,
    }
    .to_ascii_uppercase();
    crate::geo::UtmZone::parse(&z).map(|_| z)
}

/// Whether a route library entry's world `entry` belongs to the grid
/// world `id`: the same id, or a former id of its zone
/// ([`legacy_world_ids`]).
pub fn same_world(entry: &str, id: &str) -> bool {
    if entry == id {
        return true;
    }
    match world_id_zone(id) {
        Some(z) => legacy_world_ids(&z).iter().any(|l| l == entry),
        None => false,
    }
}

/// A grid tile's side (m).
pub const TILE_M: f64 = 1000.0;
/// The ground grid of the worlds the builder makes: terrain samples per
/// tile side (spec 4.3 *Resolution decision*, 2026-12-18: 5 m instead of
/// 10 m, so 1.8 m paths no longer fall between grid points). The spacing
/// is data – every package, tile file and zone carries its `samples` –
/// so grids built on the former 101 (10 m) still load.
pub const GRID_SAMPLES: u32 = 201;
/// The spacing of [`GRID_SAMPLES`] on a [`TILE_M`] tile (m).
pub const GRID_SPACING_M: f64 = TILE_M / (GRID_SAMPLES - 1) as f64;
/// A graph block's side in tiles (spec 4.7.5: uniform 8 × 8 km blocks,
/// `OCWBLK03`).
pub const BLOCK_TILES: i32 = 8;
/// A graph block's side (m).
pub const BLOCK_M: f64 = TILE_M * BLOCK_TILES as f64;
/// The side of the blocks of grids cut before spec 4.7.5 E1 (`OCWBLK01`,
/// `OCWBLK02`: 16 × 16 km), still read.
pub const LEGACY_BLOCK_TILES: i32 = 16;
/// The block sides a reader knows.
pub const BLOCK_SIZES: [i32; 2] = [BLOCK_TILES, LEGACY_BLOCK_TILES];
/// The band beyond a zone's border whose tiles are built in that zone too
/// (m, along the parallel).
pub const OVERLAP_M: f64 = 2000.0;

/// One 1 km tile of the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GridTile {
    pub zone: UtmZone,
    /// Easting and northing of the south-west corner (km).
    pub e_km: i32,
    pub n_km: i32,
}

/// One graph block of the grid: 8 × 8 km ([`BLOCK_TILES`]), or 16 × 16 km
/// in a grid cut before spec 4.7.5 E1 ([`LEGACY_BLOCK_TILES`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GridBlock {
    pub zone: UtmZone,
    /// Easting and northing of the south-west corner (km, multiples of
    /// `size`).
    pub e_km: i32,
    pub n_km: i32,
    /// The side (km): one of [`BLOCK_SIZES`].
    pub size: i32,
}

fn parse_zone(s: &str) -> Option<UtmZone> {
    let z = UtmZone::parse(s)?;
    // Only the canonical spelling ("32N"), so names compare as text.
    (z.label() == s).then_some(z)
}

impl GridTile {
    /// "32N/456/5427".
    pub fn name(&self) -> String {
        format!("{}/{}/{}", self.zone.label(), self.e_km, self.n_km)
    }

    /// Parses [`GridTile::name`].
    pub fn parse(s: &str) -> Option<Self> {
        let mut it = s.split('/');
        let zone = parse_zone(it.next()?)?;
        let e_km = it.next()?.parse().ok()?;
        let n_km = it.next()?.parse().ok()?;
        it.next().is_none().then_some(Self { zone, e_km, n_km })
    }

    /// The file of the tile in a version's folder:
    /// `tiles/32N/456/5427.ocwtile`.
    pub fn path(&self) -> String {
        format!(
            "tiles/{}/{}/{}.ocwtile",
            self.zone.label(),
            self.e_km,
            self.n_km
        )
    }

    /// The tile of a UTM package's `key` (`None`: the frame's origin is
    /// not on whole kilometres, or the tiles are not 1 km).
    pub fn of_key(frame: &UtmFrame, key: TileKey) -> Option<Self> {
        let (e0, n0) = frame_km(frame)?;
        Some(Self {
            zone: frame.zone,
            e_km: e0 + key.x,
            n_km: n0 - key.z - 1,
        })
    }

    /// This tile's key in the metres of `frame` (same zone, whole
    /// kilometres).
    pub fn key_in(&self, frame: &UtmFrame) -> Option<TileKey> {
        let (e0, n0) = frame_km(frame)?;
        (frame.zone == self.zone).then_some(TileKey {
            x: self.e_km - e0,
            z: n0 - self.n_km - 1,
        })
    }

    /// The 8 km block of the tile ([`BLOCK_TILES`]).
    pub fn block(&self) -> GridBlock {
        self.block_of(BLOCK_TILES)
    }

    /// The tile's block of side `size` km.
    pub fn block_of(&self, size: i32) -> GridBlock {
        GridBlock {
            zone: self.zone,
            e_km: self.e_km.div_euclid(size) * size,
            n_km: self.n_km.div_euclid(size) * size,
            size,
        }
    }

    /// (lat, lon) of the tile's centre.
    pub fn centre(&self) -> (f64, f64) {
        self.zone.inverse(
            (f64::from(self.e_km) + 0.5) * TILE_M,
            (f64::from(self.n_km) + 0.5) * TILE_M,
        )
    }

    /// The zone that owns the tile: the standard zone of its centre.
    pub fn owner_zone(&self) -> UtmZone {
        let (lat, lon) = self.centre();
        UtmZone::of(lat, lon)
    }

    /// The tile lies in another zone's area: it is a tile of the overlap
    /// band, built in this zone for the join.
    pub fn is_overlap(&self) -> bool {
        self.owner_zone() != self.zone
    }
}

impl GridBlock {
    /// "32N/448/5424/8" (a legacy block "32N/448/5424/16").
    pub fn name(&self) -> String {
        format!(
            "{}/{}/{}/{}",
            self.zone.label(),
            self.e_km,
            self.n_km,
            self.size
        )
    }

    /// Parses [`GridBlock::name`].
    pub fn parse(s: &str) -> Option<Self> {
        let mut it = s.split('/');
        let zone = parse_zone(it.next()?)?;
        let e_km: i32 = it.next()?.parse().ok()?;
        let n_km: i32 = it.next()?.parse().ok()?;
        let size: i32 = it.next()?.parse().ok()?;
        (it.next().is_none()
            && BLOCK_SIZES.contains(&size)
            && e_km.rem_euclid(size) == 0
            && n_km.rem_euclid(size) == 0)
            .then_some(Self {
                zone,
                e_km,
                n_km,
                size,
            })
    }

    /// The file of the block in a version's folder:
    /// `blocks/32N/448_5424_8.ocwblock` (a legacy 16 km block
    /// `blocks/32N/448_5424.ocwblock`).
    pub fn path(&self) -> String {
        if self.size == LEGACY_BLOCK_TILES {
            return format!(
                "blocks/{}/{}_{}.ocwblock",
                self.zone.label(),
                self.e_km,
                self.n_km
            );
        }
        format!(
            "blocks/{}/{}_{}_{}.ocwblock",
            self.zone.label(),
            self.e_km,
            self.n_km,
            self.size
        )
    }

    /// The 8 km block of a point in `frame`'s metres.
    pub fn at(frame: &UtmFrame, p: [f64; 2]) -> Self {
        Self::at_size(frame, p, BLOCK_TILES)
    }

    /// The block of side `size` km of a point in `frame`'s metres.
    pub fn at_size(frame: &UtmFrame, p: [f64; 2], size: i32) -> Self {
        let e = frame.easting0 + p[0];
        let n = frame.northing0 - p[1];
        let m = TILE_M * f64::from(size);
        Self {
            zone: frame.zone,
            e_km: ((e / m).floor() as i32) * size,
            n_km: ((n / m).floor() as i32) * size,
            size,
        }
    }

    /// The block's side (m).
    pub fn side_m(&self) -> f64 {
        TILE_M * f64::from(self.size)
    }

    /// The block's square in `frame`'s metres: (min, max) of x and z.
    pub fn rect_in(&self, frame: &UtmFrame) -> ([f64; 2], [f64; 2]) {
        let x0 = f64::from(self.e_km) * TILE_M - frame.easting0;
        let z1 = frame.northing0 - f64::from(self.n_km) * TILE_M;
        let side = self.side_m();
        ([x0, z1 - side], [x0 + side, z1])
    }

    /// Whether `tile` lies in this block.
    pub fn contains(&self, tile: &GridTile) -> bool {
        tile.block_of(self.size) == *self
    }
}

/// The frame's origin in whole kilometres (`None`: not on the grid).
fn frame_km(frame: &UtmFrame) -> Option<(i32, i32)> {
    let e = frame.easting0 / TILE_M;
    let n = frame.northing0 / TILE_M;
    (e.fract() == 0.0 && n.fract() == 0.0).then_some((e as i32, n as i32))
}

/// Whether `frame`'s origin lies on the grid's kilometre lines (a UTM
/// package built since spec 4.7.3 KP).
pub fn on_grid(frame: &UtmFrame) -> bool {
    frame_km(frame).is_some()
}

/// The distance (m, along the parallel) from (lat, lon) to the nearest
/// border meridian of `zone`: positive inside the zone, negative outside.
pub fn zone_border_distance_m(zone: UtmZone, lat: f64, lon: f64) -> f64 {
    let cm = zone.central_meridian();
    let d = (lon - cm + 540.0).rem_euclid(360.0) - 180.0;
    let inside_deg = 3.0 - d.abs();
    let per_deg =
        crate::geo::prime_vertical_radius(lat) * lat.to_radians().cos() * 1f64.to_radians();
    inside_deg * per_deg
}

/// The zones a tile at (lat, lon) is built in: its own zone first, then a
/// neighbouring zone whose border is within [`OVERLAP_M`] (spec 4.7.4
/// *Projection zones*: the 2 km band built in both). The standard 6°
/// zones; Norway's and Svalbard's exceptions are not overlapped.
pub fn zones_for(lat: f64, lon: f64) -> Vec<UtmZone> {
    let own = UtmZone::of(lat, lon);
    let mut out = vec![own];
    for step in [-1i32, 1] {
        let n = (i32::from(own.number) - 1 + step).rem_euclid(60) as u8 + 1;
        let Some(z) = UtmZone::new(n, own.south) else {
            continue;
        };
        if -zone_border_distance_m(z, lat, lon) <= OVERLAP_M {
            out.push(z);
        }
    }
    out
}

/// Which zone's copy of a tile a client uses where the zones overlap:
/// the zone that owns the tile's centre, so every client – and the server
/// – draws and rides the same one, whatever zone it came from.
pub fn choose_zone(tile_centre: (f64, f64)) -> UtmZone {
    UtmZone::of(tile_centre.0, tile_centre.1)
}

/// Whether a tile of `zone` whose centre is at (lat, lon) is part of the
/// zone's build: inside the zone, or in the overlap band beyond it.
pub fn built_in_zone(zone: UtmZone, lat: f64, lon: f64) -> bool {
    zone_border_distance_m(zone, lat, lon) >= -OVERLAP_M
}
