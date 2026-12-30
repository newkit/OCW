//! World package (spec §4.5, §4.7): a region cut into 1 km tiles, each with
//! road-conformed terrain heights and the road strips on it.
//!
//! Binary, little-endian (`OCWPKG01`):
//!
//! ```text
//! magic "OCWPKG01"
//! name: u32 length + UTF-8          origin lat, lon: f64 f64
//! tile size (m): f32                grid samples per side n: u32
//! tile count: u32, then per tile:
//!   tile x, z: i32 i32              n × n heights: f32 (rows along +z)
//!   road count: u32, then per road:
//!     class: u8   width: f32   point count: u32   points: [f32; 3] (x, y, z)
//! ```
//!
//! Version 2 (`OCWPKG02`) is version 1 followed by tagged sections, which
//! readers skip when they do not know the tag (so later sections can be
//! added without a new version):
//!
//! ```text
//! section count: u32, then per section:
//!   tag: [u8; 4]   payload length: u64   payload
//! ```
//!
//! Sections: `GRPH` – the road graph (spec §4.4, §4.7) for free ride and
//! junction steering (§2.2.1), see [`write_graph`]; `ROUT` – routes on the
//! graph by stable edge ID (§2.7), see [`write_routes`]; `LUSE` – land use
//! per tile and water levels (§4.6), see [`crate::landuse`]; `BLDG` –
//! building footprints with heights and roofs, see [`crate::buildings`];
//! `BTAG` – the OSM facts the houses are styled by (roof shape, levels,
//! materials, colours; spec §14 Phase 8 T4, optional), see
//! [`crate::buildings::write_building_tags`]; `BPRT` – the buildings'
//! parts (OSM `building:part`: towers, wings of other heights; spec §14
//! Phase 8 T4 v3.26, optional), see [`crate::buildings::write_building_parts`];
//! `REGN` – the region the package was cut to (box and polygon in
//! latitude / longitude), for neighbouring packages, see [`crate::region`];
//! `TZID` – the IANA time zone of the package's area ("Europe/Vaduz", UTF-8,
//! spec §14 Phase 9; packages without it fall back to a zone from their
//! origin, see `ocw_sky::zone::zone_for`); `PALT`, `ROOF`, `SEAS` – the
//! imagery sources with the regional palette, the roof colours and the
//! seasonal tint maps (spec §14 Phase 8 T3), see [`crate::look`]; `LITR` –
//! whether each road strip is lit at night (OSM `lit`, spec §14 Phase 9
//! S2), see [`crate::lamps`]; `ORTC` – the orthophoto corridor along the
//! roads (spec §14 Phase 8 T7, optional), see [`crate::ortho`]; `FRST` –
//! the measured forest, leaf type and tree cover density per cell (spec
//! §14 Phase 8 T3, optional), see [`crate::forest`]; `OBST` –
//! static obstacles near the roads (barriers, posts, the tree cells; spec
//! §14 Phase 12 K3, optional), see [`crate::obstacles`]; `PLCE` – the
//! place names (OSM `place=*`: cities, towns, villages … with their rank,
//! for the map labels; spec §4.7, §14 Phase 16 16A, optional), see
//! [`crate::places`]; `TRFC` – the road traffic rules per edge, signals,
//! bus stops and lines, car parks (spec 14 Phase 18, 18B, optional), see
//! [`crate::traffic`]; `AERO` – aerodromes, runways and helipads (18C,
//! optional), see [`crate::aero`]; `PROJ` – the map projection of the
//! local metres (UTM zone and false origin, spec 4.7.3 KP; packages
//! without it use the local rule around their origin), see
//! [`crate::geo::write_projection`]. A package
//! without sections is written as version 1, byte for byte as before.
//!
//! Tile `(x, z)` covers local metres `[x·size, (x+1)·size] × [z·size, (z+1)·size]`;
//! the grid includes both borders, so neighbouring tiles share their edge
//! samples (no cracks). The manifest with hashes and signatures (§4.7)
//! travels next to the package: see [`crate::manifest`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::aero::{AERO_TAG, Aero, read_aero, write_aero};
use crate::bridges::{
    BRIDGE_RAILS_TAG, BRIDGE_SIDES_TAG, BRIDGES_TAG, BridgeRailRecords, BridgeSideRecords, Bridges,
    apply_bridge_rails, apply_bridge_sides, read_bridge_rails, read_bridge_sides, read_bridges,
    write_bridge_rails, write_bridge_sides, write_bridges,
};
use crate::buildings::{
    BUILDING_PARTS_TAG, BUILDING_TAGS_TAG, BUILDINGS_TAG, Buildings, apply_building_parts,
    apply_building_tags, read_building_parts, read_building_tags, read_buildings,
    write_building_parts, write_building_tags, write_buildings,
};
use crate::forest::{FOREST_TAG, read_forest, write_forest};
use crate::geo::{PROJECTION_TAG, Projection, read_projection, write_projection};
use crate::graph::{BikeAccess, Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
use crate::graph_route::{GraphRoute, RouteStep};
use crate::junction::section::{
    JUNCTIONS_TAG, JunctionData, MINI_ROUNDABOUTS_TAG, STRIP_EDGES_TAG, read_junctions,
    read_mini_roundabouts, read_strip_edges, write_junctions, write_mini_roundabouts,
    write_strip_edges,
};
use crate::lamps::{ROAD_LIT_TAG, RoadLit, read_road_lit, write_road_lit};
use crate::landmarks::{LANDMARKS_TAG, read_landmarks, write_landmarks};
use crate::landuse::{LANDUSE_TAG, LandUse, read_landuse, write_landuse};
use crate::look::{
    PALETTE_TAG, ROOFS_TAG, RegionLook, SEASONS_TAG, read_palette, read_roofs, read_seasons,
    write_palette, write_roofs, write_seasons,
};
use crate::obstacles::{OBSTACLES_TAG, Obstacles, read_obstacles, write_obstacles};
use crate::ortho::{ORTHO_TAG, read_ortho, write_ortho};
use crate::places::{PLACES_TAG, Places, read_places, write_places};
use crate::region::{PackageRegion, REGION_TAG, read_region, write_region};
use crate::road_condition::{
    ROAD_CONDITION_TAG, RoadCondition, read_road_condition, write_road_condition,
};
use crate::road_dress::{ROAD_DRESS_TAG, RoadDress, read_road_dress, write_road_dress};
use crate::road_surface::{ROAD_SURFACE_TAG, RoadSurface, read_road_surfaces, write_road_surfaces};
use crate::traffic::{TRAFFIC_TAG, TrafficData, read_traffic, write_traffic};
use crate::vegetation::{VEGETATION_TAG, read_vegetation, write_vegetation};
use crate::water_lines::{WATER_LINES_TAG, read_water_lines, write_water_lines};

pub const MAGIC: &[u8; 8] = b"OCWPKG01";
/// Version 2: version 1 plus tagged sections (the road graph).
pub const MAGIC_V2: &[u8; 8] = b"OCWPKG02";
/// Section tag of the road graph.
pub const GRAPH_TAG: &[u8; 4] = b"GRPH";
/// Section tag of the routes on the road graph (spec §2.7).
pub const ROUTES_TAG: &[u8; 4] = b"ROUT";
/// The client draws package road strips this far above their centre line
/// heights (spec §4.3; the same height as the terrain would z-fight).
pub const ROAD_LIFT_M: f64 = 0.02;
/// Section tag of the time zone id (spec §14 Phase 9).
pub const TIME_ZONE_TAG: &[u8; 4] = b"TZID";
/// Layout version inside the graph section.
const GRAPH_VERSION: u32 = 1;

/// Index of a tile in the package grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileKey {
    pub x: i32,
    pub z: i32,
}

impl TileKey {
    pub fn containing(p: [f64; 2], size: f64) -> Self {
        Self {
            x: (p[0] / size).floor() as i32,
            z: (p[1] / size).floor() as i32,
        }
    }

    pub fn origin(&self, size: f64) -> [f64; 2] {
        [f64::from(self.x) * size, f64::from(self.z) * size]
    }

    /// Chebyshev distance in tiles.
    pub fn ring(&self, other: TileKey) -> i32 {
        (self.x - other.x).abs().max((self.z - other.z).abs())
    }
}

/// A road strip on a tile: centreline with heights, local metres.
#[derive(Debug, Clone, PartialEq)]
pub struct RoadStrip {
    pub class: RoadClass,
    pub width_m: f32,
    pub points: Vec<[f32; 3]>,
    /// The look of the road (section `RSRF`; packages without it get the
    /// category's default, [`RoadSurface::of_class`]).
    pub surface: RoadSurface,
    /// Lanes, markings, kerbs, sidewalks and crossings (section `RDRS`,
    /// spec §14 Phase 8 T5; packages without it get the class default,
    /// [`RoadDress::of_class`]).
    pub dress: RoadDress,
    /// Lit at night (section `LITR`, OSM `lit`, spec §14 Phase 9 S2;
    /// packages without it: [`RoadLit::Unknown`], lit in towns).
    pub lit: RoadLit,
    /// OSM `smoothness`, `tracktype` and the `surface` value (section
    /// `RCND`, spec §4.6 *Road damage*; packages without it:
    /// [`RoadCondition::UNKNOWN`], the condition is estimated).
    pub condition: RoadCondition,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tile {
    pub key: TileKey,
    /// `n × n` terrain heights, row-major along +z, covering the tile with
    /// both borders.
    pub heights: Vec<f32>,
    pub roads: Vec<RoadStrip>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorldPackage {
    pub name: String,
    /// Projection centre of the local metres (lat, lon).
    pub origin: (f64, f64),
    pub tile_size_m: f32,
    /// Grid samples per tile side (including both borders).
    pub samples: u32,
    pub tiles: BTreeMap<TileKey, Tile>,
    /// The road graph (version 2 packages; `None` in version 1). Shared:
    /// the copies of a package (a streamed one's resident versions, the
    /// world set, the ride's network) hold one graph (spec §14 Phase 10 B2,
    /// the memory per resident tile).
    pub graph: Option<Arc<RoadGraph>>,
    /// Land use and water levels per tile (section `LUSE`; `None` in older
    /// packages, the renderer then falls back to plain grass).
    pub landuse: Option<LandUse>,
    /// Buildings per tile (section `BLDG`).
    pub buildings: Option<Buildings>,
    /// Bridge structures per tile (section `BRDG`, spec §4.8.6; `None` in
    /// older packages: their bridges are plain road strips).
    pub bridges: Option<Bridges>,
    /// Routes on the road graph (section `ROUT`, spec §2.7).
    pub routes: Vec<GraphRoute>,
    /// The region the roads were cut to (section `REGN`; `None` in older
    /// packages, which then cannot have neighbours, spec §2.2.2).
    pub region: Option<PackageRegion>,
    /// The IANA time zone of the area (section `TZID`, spec §14 Phase 9),
    /// set by the world builder; `None` in older packages.
    pub time_zone: Option<String>,
    /// The region's measured look from open imagery (sections `PALT`,
    /// `ROOF`, `SEAS`, spec §14 Phase 8 T3); empty in older packages,
    /// which then keep the renderer's default colours.
    pub look: RegionLook,
    /// Static obstacles near the roads (section `OBST`, spec §14 Phase 12
    /// K3: barriers, posts, the tree cells); `None` in older packages.
    pub obstacles: Option<Obstacles>,
    /// The place names (section `PLCE`, spec §4.7, §14 Phase 16 16A: OSM
    /// `place=*` with their rank, for the map labels); `None` in older
    /// packages, which then have no place names.
    pub places: Option<Places>,
    /// The stored junctions (sections `JNCT` and `RDGE`, spec §4.7, §4.8.8
    /// J2: the junction rules and patch outlines, the edge of every road
    /// strip); `None` in older packages, whose junctions are computed from
    /// the graph with the same result.
    pub junctions: Option<std::sync::Arc<JunctionData>>,
    /// The road traffic rules (section `TRFC`, spec 14 Phase 18, 18B: per
    /// edge access, one-way, lanes, limits, parking; signals, bus stops
    /// and lines, car parks); `None` in older packages ("no traffic
    /// data": [`crate::traffic::RoadRules`] gives the implied rules by
    /// class). Shared like the graph.
    pub traffic: Option<Arc<TrafficData>>,
    /// Aerodromes, runways and helipads (section `AERO`, 18C); `None` in
    /// older packages.
    pub aero: Option<Aero>,
    /// The map projection of the local metres (section `PROJ`, spec 4.7.3
    /// KP: UTM); `None` = the local rule around [`origin`](Self::origin),
    /// as every package before it. Use [`projection`](Self::projection).
    pub projection: Option<Projection>,
}

impl WorldPackage {
    /// The projection of the package's metres: its `PROJ` section's, else
    /// the local rule around its origin.
    pub fn projection(&self) -> Projection {
        self.projection
            .unwrap_or_else(|| Projection::local(self.origin.0, self.origin.1))
    }

    /// Places the package's metres with `p` (spec 4.7.3 KP): the header
    /// origin becomes `p`'s origin, and a UTM projection is written as the
    /// `PROJ` section (the local rule needs none).
    pub fn set_projection(&mut self, p: Projection) {
        self.origin = p.origin();
        self.projection = (!p.is_local()).then_some(p);
    }

    pub fn spacing_m(&self) -> f64 {
        f64::from(self.tile_size_m) / f64::from(self.samples - 1)
    }

    /// The lowest and highest terrain height of all tiles (m); `None`
    /// without tiles.
    pub fn height_range(&self) -> Option<(f32, f32)> {
        self.tiles
            .values()
            .flat_map(|t| t.heights.iter().copied())
            .filter(|h| h.is_finite())
            .fold(None, |r, h| match r {
                None => Some((h, h)),
                Some((lo, hi)) => Some((lo.min(h), hi.max(h))),
            })
    }

    /// Terrain height at local (x, z), bilinear within its tile.
    pub fn height(&self, x: f64, z: f64) -> Option<f64> {
        let size = f64::from(self.tile_size_m);
        let key = TileKey::containing([x, z], size);
        let tile = self.tiles.get(&key)?;
        let o = key.origin(size);
        let n = self.samples as usize;
        let s = self.spacing_m();
        let (fx, fz) = (
            ((x - o[0]) / s).clamp(0.0, (n - 1) as f64),
            ((z - o[1]) / s).clamp(0.0, (n - 1) as f64),
        );
        let (i, k) = ((fx as usize).min(n - 2), (fz as usize).min(n - 2));
        let (tx, tz) = (fx - i as f64, fz - k as f64);
        let h = |i: usize, k: usize| f64::from(tile.heights[k * n + i]);
        let top = h(i, k) * (1.0 - tx) + h(i + 1, k) * tx;
        let bottom = h(i, k + 1) * (1.0 - tx) + h(i + 1, k + 1) * tx;
        Some(top * (1.0 - tz) + bottom * tz)
    }

    /// Height of the rendered terrain surface: the tile grid triangulated
    /// like the client mesh (cells split along (i+1, k)–(i, k+1)).
    pub fn surface_height(&self, x: f64, z: f64) -> Option<f64> {
        let size = f64::from(self.tile_size_m);
        let key = TileKey::containing([x, z], size);
        let tile = self.tiles.get(&key)?;
        let o = key.origin(size);
        let n = self.samples as usize;
        let s = self.spacing_m();
        let (fx, fz) = (
            ((x - o[0]) / s).clamp(0.0, (n - 1) as f64),
            ((z - o[1]) / s).clamp(0.0, (n - 1) as f64),
        );
        let (i, k) = ((fx as usize).min(n - 2), (fz as usize).min(n - 2));
        let (tx, tz) = (fx - i as f64, fz - k as f64);
        let h = |i: usize, k: usize| f64::from(tile.heights[k * n + i]);
        let (h00, h10, h01, h11) = (h(i, k), h(i + 1, k), h(i, k + 1), h(i + 1, k + 1));
        Some(if tx + tz <= 1.0 {
            h00 + tx * (h10 - h00) + tz * (h01 - h00)
        } else {
            h11 + (1.0 - tx) * (h01 - h11) + (1.0 - tz) * (h10 - h11)
        })
    }

    /// Heights of the road surface centre lines at local (x, z): one per
    /// road strip segment of the tile whose surface covers the point
    /// (within half its width of the centre line, height interpolated
    /// along it); empty off every road. The client draws the strips
    /// [`ROAD_LIFT_M`] above these heights.
    pub fn road_heights(&self, x: f64, z: f64) -> Vec<f64> {
        self.road_heights_along(x, z, None)
    }

    /// [`Self::road_heights`] of the strips running along `direction`
    /// (horizontal unit vector x, z; within about 25°, either way), if
    /// given: a road crossing over or under it, or a side road at a
    /// junction, is left out.
    pub fn road_heights_along(&self, x: f64, z: f64, direction: Option<[f64; 2]>) -> Vec<f64> {
        let size = f64::from(self.tile_size_m);
        let Some(tile) = self.tiles.get(&TileKey::containing([x, z], size)) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for r in &tile.roads {
            let half = f64::from(r.width_m) / 2.0;
            for w in r.points.windows(2) {
                let (a, b) = (w[0].map(f64::from), w[1].map(f64::from));
                let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
                let len2 = dx * dx + dz * dz;
                if len2 < 1e-12 {
                    continue;
                }
                if let Some(d) = direction
                    && (d[0] * dx + d[1] * dz).abs() < 0.9 * len2.sqrt()
                {
                    continue;
                }
                // Only where the point lies beside the segment: beyond its
                // ends the neighbouring segment holds it (the end height
                // would be a second, stale height of the same road).
                let t = ((x - a[0]) * dx + (z - a[2]) * dz) / len2;
                if !(0.0..=1.0).contains(&t) {
                    continue;
                }
                let (cx, cz) = (a[0] + dx * t, a[2] + dz * t);
                if (x - cx).powi(2) + (z - cz).powi(2) <= half * half {
                    out.push(a[1] + (b[1] - a[1]) * t);
                }
            }
        }
        out
    }

    /// Where the terrain surface rises above a road (it would show through
    /// the road surface): sampled every `step` m along each road strip and
    /// every 0.25 m across it. Returns (worst excess in m, its position,
    /// number of samples above the road, number of samples).
    pub fn road_pokes(&self, step: f64) -> (f64, [f64; 2], usize, usize) {
        let (mut worst, mut at, mut above, mut total) = (0.0f64, [0.0, 0.0], 0, 0);
        for tile in self.tiles.values() {
            for r in &tile.roads {
                let half = f64::from(r.width_m) / 2.0;
                for w in r.points.windows(2) {
                    let (a, b) = (w[0].map(f64::from), w[1].map(f64::from));
                    let len = ((b[0] - a[0]).powi(2) + (b[2] - a[2]).powi(2)).sqrt();
                    if len < 1e-6 {
                        continue;
                    }
                    let (dx, dz) = ((b[0] - a[0]) / len, (b[2] - a[2]) / len);
                    let steps = (len / step).ceil() as usize;
                    for j in 0..steps {
                        let t = j as f64 * step / len;
                        let (cx, cy, cz) = (
                            a[0] + (b[0] - a[0]) * t,
                            a[1] + (b[1] - a[1]) * t,
                            a[2] + (b[2] - a[2]) * t,
                        );
                        let mut off = -half;
                        while off <= half + 1e-9 {
                            let (x, z) = (cx - dz * off, cz + dx * off);
                            if let Some(h) = self.surface_height(x, z) {
                                total += 1;
                                let excess = h - cy;
                                if excess > 0.0 {
                                    above += 1;
                                    if excess > worst {
                                        worst = excess;
                                        at = [x, z];
                                    }
                                }
                            }
                            off += 0.25;
                        }
                    }
                }
            }
        }
        (worst, at, above, total)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = Vec::new();
        let mut sections: Vec<(&[u8; 4], Vec<u8>)> = Vec::new();
        if let Some(graph) = &self.graph {
            let mut payload = Vec::new();
            write_graph(graph, &mut payload);
            sections.push((GRAPH_TAG, payload));
        }
        if !self.routes.is_empty() {
            let mut payload = Vec::new();
            write_routes(&self.routes, &mut payload);
            sections.push((ROUTES_TAG, payload));
        }
        if let Some(l) = &self.landuse {
            let mut payload = Vec::new();
            write_landuse(l, &mut payload);
            sections.push((LANDUSE_TAG, payload));
        }
        if let Some(t) = &self.buildings {
            let mut payload = Vec::new();
            write_buildings(t, &mut payload);
            sections.push((BUILDINGS_TAG, payload));
            let mut payload = Vec::new();
            if write_building_tags(t, &mut payload) {
                sections.push((BUILDING_TAGS_TAG, payload));
            }
            let mut payload = Vec::new();
            if write_building_parts(t, &mut payload) {
                sections.push((BUILDING_PARTS_TAG, payload));
            }
        }
        if let Some(r) = &self.region {
            let mut payload = Vec::new();
            write_region(r, &mut payload);
            sections.push((REGION_TAG, payload));
        }
        if let Some(t) = &self.bridges {
            let mut payload = Vec::new();
            write_bridges(t, &mut payload);
            sections.push((BRIDGES_TAG, payload));
            let mut payload = Vec::new();
            if write_bridge_rails(t, &mut payload) {
                sections.push((BRIDGE_RAILS_TAG, payload));
            }
            let mut payload = Vec::new();
            if write_bridge_sides(t, &mut payload) {
                sections.push((BRIDGE_SIDES_TAG, payload));
            }
        }
        if let Some(z) = &self.time_zone {
            sections.push((TIME_ZONE_TAG, z.as_bytes().to_vec()));
        }
        if let Some(p) = self.projection.filter(|p| !p.is_local()) {
            let mut payload = Vec::new();
            write_projection(&p, &mut payload);
            sections.push((PROJECTION_TAG, payload));
        }
        if let Some(p) = &self.look.palette {
            let mut payload = Vec::new();
            write_palette(p, &mut payload);
            sections.push((PALETTE_TAG, payload));
        }
        if let Some(r) = &self.look.roofs {
            let mut payload = Vec::new();
            write_roofs(r, &mut payload);
            sections.push((ROOFS_TAG, payload));
        }
        if let Some(s) = &self.look.seasons {
            let mut payload = Vec::new();
            write_seasons(s, &mut payload);
            sections.push((SEASONS_TAG, payload));
        }
        if let Some(f) = &self.look.forest {
            let mut payload = Vec::new();
            write_forest(f, &mut payload);
            sections.push((FOREST_TAG, payload));
        }
        if let Some(v) = &self.look.vegetation {
            let mut payload = Vec::new();
            write_vegetation(v, &mut payload);
            sections.push((VEGETATION_TAG, payload));
        }
        if let Some(t) = &self.look.tunnels {
            let mut payload = Vec::new();
            crate::tunnels::write_tunnels(t, &mut payload);
            sections.push((crate::tunnels::TUNNELS_TAG, payload));
        }
        if let Some(l) = self.look.road_layers.as_ref().filter(|l| !l.is_empty()) {
            let mut payload = Vec::new();
            crate::road_layers::write_road_layers(l, &mut payload);
            sections.push((crate::road_layers::ROAD_LAYERS_TAG, payload));
        }
        if let Some(w) = &self.look.water_lines {
            let mut payload = Vec::new();
            write_water_lines(w, &mut payload);
            sections.push((WATER_LINES_TAG, payload));
        }
        if !self.look.water_detail.is_empty() {
            sections.push((
                crate::water_detail::TAG,
                crate::water_detail::write(&self.look.water_detail),
            ));
        }
        if let Some(o) = &self.look.ortho {
            let mut payload = Vec::new();
            write_ortho(o, &mut payload);
            sections.push((ORTHO_TAG, payload));
        }
        if let Some(o) = &self.obstacles {
            let mut payload = Vec::new();
            write_obstacles(o, &mut payload);
            sections.push((OBSTACLES_TAG, payload));
        }
        if let Some(p) = &self.places {
            let mut payload = Vec::new();
            write_places(p, &mut payload);
            sections.push((PLACES_TAG, payload));
            if !p.landmarks.is_empty() {
                let mut payload = Vec::new();
                write_landmarks(&p.landmarks, &mut payload);
                sections.push((LANDMARKS_TAG, payload));
            }
        }
        if let Some(t) = &self.traffic {
            let mut payload = Vec::new();
            write_traffic(t, &mut payload);
            sections.push((TRAFFIC_TAG, payload));
        }
        if let Some(a) = &self.aero {
            let mut payload = Vec::new();
            write_aero(a, &mut payload);
            sections.push((AERO_TAG, payload));
        }
        if let Some(j) = &self.junctions {
            if let Some(i) = &j.index {
                let mut payload = Vec::new();
                write_junctions(i, &mut payload);
                sections.push((JUNCTIONS_TAG, payload));
            }
            if let Some(s) = &j.strip_edges {
                let mut payload = Vec::new();
                write_strip_edges(s, &mut payload);
                sections.push((STRIP_EDGES_TAG, payload));
            }
            if let Some(m) = &j.mini_roundabouts {
                let mut payload = Vec::new();
                write_mini_roundabouts(m, &mut payload);
                sections.push((MINI_ROUNDABOUTS_TAG, payload));
            }
        }
        let mut payload = Vec::new();
        if write_road_surfaces(
            self.tiles.values().map(|t| (t.key, t.roads.as_slice())),
            &mut payload,
        ) {
            sections.push((ROAD_SURFACE_TAG, payload));
        }
        let mut payload = Vec::new();
        if write_road_dress(
            self.tiles.values().map(|t| (t.key, t.roads.as_slice())),
            &mut payload,
        ) {
            sections.push((ROAD_DRESS_TAG, payload));
        }
        let mut payload = Vec::new();
        if write_road_lit(
            self.tiles.values().map(|t| (t.key, t.roads.as_slice())),
            &mut payload,
        ) {
            sections.push((ROAD_LIT_TAG, payload));
        }
        let mut payload = Vec::new();
        if write_road_condition(
            self.tiles.values().map(|t| (t.key, t.roads.as_slice())),
            &mut payload,
        ) {
            sections.push((ROAD_CONDITION_TAG, payload));
        }
        b.extend_from_slice(if sections.is_empty() { MAGIC } else { MAGIC_V2 });
        b.extend((self.name.len() as u32).to_le_bytes());
        b.extend(self.name.as_bytes());
        b.extend(self.origin.0.to_le_bytes());
        b.extend(self.origin.1.to_le_bytes());
        b.extend(self.tile_size_m.to_le_bytes());
        b.extend(self.samples.to_le_bytes());
        b.extend((self.tiles.len() as u32).to_le_bytes());
        for t in self.tiles.values() {
            write_tile_record(t, &mut b);
        }
        if !sections.is_empty() {
            b.extend((sections.len() as u32).to_le_bytes());
            for (tag, payload) in sections {
                b.extend_from_slice(tag);
                b.extend((payload.len() as u64).to_le_bytes());
                b.extend(payload);
            }
        }
        b
    }

    /// The route named `name` (case-insensitive), if the package has it.
    pub fn route(&self, name: &str) -> Option<&GraphRoute> {
        self.routes
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case(name))
    }

    /// Adds `route`, replacing one with the same name.
    pub fn put_route(&mut self, route: GraphRoute) {
        self.routes
            .retain(|r| !r.name.eq_ignore_ascii_case(&route.name));
        self.routes.push(route);
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        Self::decode(bytes, true)
    }

    /// The package without its bulk: the tiles are there by key only
    /// (no heights, no road strips), land use and buildings are left out;
    /// the road graph, routes and region are complete. What a neighbouring
    /// package needs until the rider comes near it (spec §2.2.2, §15): a
    /// fraction of the memory of [`WorldPackage::from_bytes`].
    pub fn skeleton_from_bytes(bytes: &[u8]) -> Result<Self, String> {
        Self::decode(bytes, false)
    }

    /// [`WorldPackage::skeleton_from_bytes`] from the `header` chunk, the
    /// tile keys and, for version 2, the `sections` chunk followed by the
    /// `section …` chunks the skeleton reads (others may be left out):
    /// a neighbour's skeleton without reading its whole file (spec 4.7.4
    /// S-1).
    pub fn skeleton_from_parts(
        header: &[u8],
        tiles: impl IntoIterator<Item = TileKey>,
        sections: &[u8],
    ) -> Result<Self, String> {
        let mut r = Bytes::new(header);
        let head = read_head(&mut r)?;
        r.finish("package header")?;
        let s = if head.version >= 2 {
            let mut r = Bytes::new(sections);
            let s = read_sections(&mut r, head.samples, false, true, &[])?;
            r.finish("package sections")?;
            s
        } else {
            Sections::default()
        };
        let tiles = tiles
            .into_iter()
            .map(|key| {
                (
                    key,
                    Tile {
                        key,
                        heights: Vec::new(),
                        roads: Vec::new(),
                    },
                )
            })
            .collect();
        Ok(s.into_package(head, tiles))
    }

    /// The tags of the sections [`WorldPackage::skeleton_from_bytes`]
    /// decodes (the rest is stepped over).
    pub const SKELETON_SECTIONS: &'static [&'static [u8; 4]] = &[
        GRAPH_TAG,
        ROUTES_TAG,
        REGION_TAG,
        TIME_ZONE_TAG,
        PALETTE_TAG,
        crate::tunnels::TUNNELS_TAG,
        crate::road_layers::ROAD_LAYERS_TAG,
        OBSTACLES_TAG,
        PLACES_TAG,
        LANDMARKS_TAG,
        TRAFFIC_TAG,
        AERO_TAG,
        PROJECTION_TAG,
    ];

    /// Whether the tiles hold their terrain (not a skeleton).
    pub fn has_bulk(&self) -> bool {
        self.tiles.values().any(|t| !t.heights.is_empty()) || self.tiles.is_empty()
    }

    fn decode(bytes: &[u8], full: bool) -> Result<Self, String> {
        let mut r = Bytes { b: bytes, pos: 0 };
        let head = read_head(&mut r)?;
        let mut tiles = BTreeMap::new();
        for _ in 0..head.tile_count {
            let tile = read_tile(&mut r, head.samples, full)?;
            tiles.insert(tile.key, tile);
        }
        let sections = if head.version >= 2 {
            read_sections(&mut r, head.samples, full, false, &[])?
        } else {
            Sections::default()
        };
        if r.pos != bytes.len() {
            return Err("trailing bytes after the last tile or section".into());
        }
        for (key, surfaces) in &sections.surfaces {
            let tile = tiles
                .get_mut(key)
                .ok_or("road surfaces of a tile the package does not have")?;
            apply_surfaces(tile, surfaces)?;
        }
        for (key, dress) in &sections.dress {
            let tile = tiles
                .get_mut(key)
                .ok_or("road dress of a tile the package does not have")?;
            apply_dress(tile, dress)?;
        }
        for (key, lit) in &sections.lit {
            let tile = tiles
                .get_mut(key)
                .ok_or("road lit state of a tile the package does not have")?;
            apply_lit(tile, lit)?;
        }
        for (key, c) in &sections.condition {
            let tile = tiles
                .get_mut(key)
                .ok_or("road condition of a tile the package does not have")?;
            apply_condition(tile, c)?;
        }
        Ok(sections.into_package(head, tiles))
    }

    /// Approximate memory of the tiles' terrain and road strips (bytes):
    /// what a streaming client counts against its memory budget.
    pub fn tile_bytes(&self) -> u64 {
        self.tiles.values().map(Tile::approx_bytes).sum::<u64>()
            + self
                .look
                .water_detail
                .values()
                .map(|t| t.resident_bytes())
                .sum::<u64>()
    }
}

impl Tile {
    /// Approximate memory of the tile (heights, road points, strip
    /// overhead) in bytes.
    pub fn approx_bytes(&self) -> u64 {
        let points: usize = self.roads.iter().map(|r| r.points.len()).sum();
        (self.heights.len() * 4
            + points * 12
            + self.roads.len() * std::mem::size_of::<RoadStrip>()
            + std::mem::size_of::<Tile>()) as u64
    }
}

/// The fixed fields of a package before its tiles: what the manifest's
/// `header` chunk holds (spec §4.7).
#[derive(Debug, Clone, PartialEq)]
pub struct PackageHead {
    /// 1 (`OCWPKG01`) or 2 (`OCWPKG02`, with sections).
    pub version: u32,
    pub name: String,
    pub origin: (f64, f64),
    pub tile_size_m: f32,
    pub samples: u32,
    pub tile_count: u32,
}

/// The head of a package from its `header` chunk alone (a region
/// download needs the tile size before any other chunk).
pub fn read_package_head(header: &[u8]) -> Result<PackageHead, String> {
    let mut r = Bytes::new(header);
    let head = read_head(&mut r)?;
    r.finish("package header")?;
    Ok(head)
}

fn read_head(r: &mut Bytes) -> Result<PackageHead, String> {
    let version = match r.take(8)? {
        m if m == MAGIC => 1,
        m if m == MAGIC_V2 => 2,
        m if m.starts_with(b"OCWPKG") => {
            return Err(format!(
                "world package version {} is not supported (this build reads 01 and 02); please update",
                String::from_utf8_lossy(&m[6..])
            ));
        }
        _ => return Err("not an OCW world package (OCWPKG01/02)".into()),
    };
    let name_len = r.u32()? as usize;
    let name = String::from_utf8(r.take(name_len)?.to_vec()).map_err(|e| e.to_string())?;
    let origin = (r.f64()?, r.f64()?);
    let tile_size_m = r.f32()?;
    let samples = r.u32()?;
    if samples < 2 {
        return Err("tile grid needs at least 2 samples".into());
    }
    let tile_count = r.u32()?;
    Ok(PackageHead {
        version,
        name,
        origin,
        tile_size_m,
        samples,
        tile_count,
    })
}

/// One tile; without `full` only its key (the bytes are skipped).
fn read_tile(r: &mut Bytes, samples: u32, full: bool) -> Result<Tile, String> {
    let key = TileKey {
        x: r.i32()?,
        z: r.i32()?,
    };
    let n = samples as usize * samples as usize;
    if !full {
        r.take(n * 4)?;
        for _ in 0..r.u32()? {
            r.take(5)?;
            let pts = r.u32()? as usize;
            r.take(pts * 12)?;
        }
        return Ok(Tile {
            key,
            heights: Vec::new(),
            roads: Vec::new(),
        });
    }
    let heights = (0..n).map(|_| r.f32()).collect::<Result<_, _>>()?;
    let roads_n = r.u32()?;
    let mut roads = Vec::with_capacity(roads_n as usize);
    for _ in 0..roads_n {
        let class = class_from(r.u8()?)?;
        let width_m = r.f32()?;
        let pts = r.u32()?;
        let points = (0..pts)
            .map(|_| Ok([r.f32()?, r.f32()?, r.f32()?]))
            .collect::<Result<_, String>>()?;
        roads.push(RoadStrip {
            class,
            width_m,
            points,
            surface: RoadSurface::of_class(class),
            dress: RoadDress::of_class(class, width_m),
            lit: RoadLit::Unknown,
            condition: Default::default(),
        });
    }
    Ok(Tile {
        key,
        heights,
        roads,
    })
}

fn apply_surfaces(tile: &mut Tile, surfaces: &[RoadSurface]) -> Result<(), String> {
    if surfaces.len() != tile.roads.len() {
        return Err("road surfaces do not match the tile's road strips".into());
    }
    for (strip, s) in tile.roads.iter_mut().zip(surfaces) {
        strip.surface = *s;
    }
    Ok(())
}

fn apply_lit(tile: &mut Tile, lit: &[RoadLit]) -> Result<(), String> {
    if lit.len() != tile.roads.len() {
        return Err("road lit states do not match the tile's road strips".into());
    }
    for (strip, l) in tile.roads.iter_mut().zip(lit) {
        strip.lit = *l;
    }
    Ok(())
}

fn apply_condition(tile: &mut Tile, c: &[RoadCondition]) -> Result<(), String> {
    if c.len() != tile.roads.len() {
        return Err("road conditions do not match the tile's road strips".into());
    }
    for (strip, c) in tile.roads.iter_mut().zip(c) {
        strip.condition = *c;
    }
    Ok(())
}

fn apply_dress(tile: &mut Tile, dress: &[RoadDress]) -> Result<(), String> {
    if dress.len() != tile.roads.len() {
        return Err("road dress does not match the tile's road strips".into());
    }
    for (strip, d) in tile.roads.iter_mut().zip(dress) {
        strip.dress = d.clone();
    }
    Ok(())
}

/// The tagged sections of a version 2 package, decoded; the road surfaces
/// and dress stay per tile until their tiles are there.
#[derive(Default)]
struct Sections {
    graph: Option<RoadGraph>,
    landuse: Option<LandUse>,
    /// A streamed package's land use, kept encoded.
    landuse_index: Option<crate::landuse::LandUseIndex>,
    buildings: Option<Buildings>,
    bridges: Option<Bridges>,
    routes: Vec<GraphRoute>,
    region: Option<PackageRegion>,
    time_zone: Option<String>,
    look: RegionLook,
    obstacles: Option<Obstacles>,
    places: Option<Places>,
    surfaces: Vec<(TileKey, Vec<RoadSurface>)>,
    dress: Vec<(TileKey, Vec<RoadDress>)>,
    lit: Vec<(TileKey, Vec<RoadLit>)>,
    condition: Vec<(TileKey, Vec<RoadCondition>)>,
    junctions: JunctionData,
    traffic: Option<TrafficData>,
    aero: Option<Aero>,
    projection: Option<Projection>,
}

impl Sections {
    /// Keeps the per-tile parts read so far only for the tiles in `keep`
    /// (what [`WorldPackage::cut`] and [`StreamedPackage::keep_tiles`]
    /// keep; the graph, routes and places stay whole).
    fn trim(&mut self, keep: &BTreeSet<TileKey>) {
        let k = |key: &TileKey| keep.contains(key);
        if let Some(b) = self.buildings.as_mut() {
            b.retain(|key, _| k(key));
        }
        if let Some(b) = self.bridges.as_mut() {
            b.retain(|key, _| k(key));
        }
        if let Some(r) = self.look.roofs.as_mut() {
            r.retain(|key, _| k(key));
        }
        if let Some(s) = self.look.seasons.as_mut() {
            s.tiles.retain(|key, _| k(key));
        }
        if let Some(f) = self.look.forest.as_mut() {
            f.tiles.retain(|key, _| k(key));
        }
        if let Some(v) = self.look.vegetation.as_mut() {
            v.tiles.retain(|key, _| k(key));
        }
        self.look.water_detail.retain(|key, _| k(key));
        if let Some(w) = self.look.water_lines.as_mut() {
            w.tiles.retain(|key, _| k(key));
        }
        if let Some(o) = self.obstacles.as_mut() {
            o.tiles.retain(|key, _| k(key));
        }
        if let Some(l) = self.landuse_index.as_mut()
            && l.len() > keep.len()
        {
            l.retain(keep);
        }
        self.surfaces.retain(|(key, _)| k(key));
        self.dress.retain(|(key, _)| k(key));
        self.lit.retain(|(key, _)| k(key));
        self.condition.retain(|(key, _)| k(key));
    }

    fn into_package(self, head: PackageHead, tiles: BTreeMap<TileKey, Tile>) -> WorldPackage {
        let junctions = (self.junctions.index.is_some()
            || self.junctions.strip_edges.is_some()
            || self.junctions.mini_roundabouts.is_some())
        .then(|| std::sync::Arc::new(self.junctions));
        WorldPackage {
            junctions,
            name: head.name,
            origin: head.origin,
            tile_size_m: head.tile_size_m,
            samples: head.samples,
            tiles,
            graph: self.graph.map(Arc::new),
            landuse: self.landuse,
            buildings: self.buildings,
            bridges: self.bridges,
            routes: self.routes,
            region: self.region,
            time_zone: self.time_zone,
            look: self.look,
            obstacles: self.obstacles,
            places: self.places,
            traffic: self.traffic.map(Arc::new),
            aero: self.aero,
            projection: self.projection,
        }
    }
}

/// The section count and the sections (version 2); without `full` the
/// bulk (land use, buildings, bridges, roofs, seasons, road looks, the
/// orthophoto corridor) is skipped. `streamed`: the sections come as
/// chunks of which a client may leave optional ones out (the orthophoto
/// corridor, [`STREAM_SKIPPED_SECTIONS`]), so fewer than the count may
/// follow.
fn read_sections(
    r: &mut Bytes,
    samples: u32,
    full: bool,
    streamed: bool,
    skip: &[[u8; 4]],
) -> Result<Sections, String> {
    let mut reader = SectionReader::new(samples, full, streamed);
    let count = r.u32()?;
    for _ in 0..count {
        if streamed && r.pos == r.b.len() {
            break;
        }
        let tag: [u8; 4] = r.arr()?;
        let len = usize::try_from(r.u64()?).map_err(|_| "section too large")?;
        let payload = r.take(len)?;
        if !skip.contains(&tag) {
            reader.section(tag, payload)?;
        }
    }
    Ok(reader.finish())
}

/// The sections read one at a time ([`read_sections`], and
/// [`StreamedPackage::from_chunks`] over the base's chunks without
/// joining them first).
struct SectionReader {
    s: Sections,
    building_tags: Option<crate::buildings::BuildingTagRecords>,
    building_parts: Option<crate::buildings::BuildingPartRecords>,
    bridge_rails: Option<BridgeRailRecords>,
    bridge_sides: Option<BridgeSideRecords>,
    samples: u32,
    full: bool,
    streamed: bool,
    /// Keep the per-tile parts of these tiles only, cut after each
    /// section ([`StreamedPackage::from_chunks_kept`]).
    keep: Option<BTreeSet<TileKey>>,
}

impl SectionReader {
    fn new(samples: u32, full: bool, streamed: bool) -> Self {
        Self {
            s: Sections::default(),
            building_tags: None,
            building_parts: None,
            bridge_rails: None,
            bridge_sides: None,
            samples,
            full,
            streamed,
            keep: None,
        }
    }

    /// One section's payload, cut to [`SectionReader::keep`].
    fn section(&mut self, tag: [u8; 4], payload: &[u8]) -> Result<(), String> {
        self.read_section(tag, payload)?;
        if let Some(keep) = &self.keep {
            self.s.trim(keep);
        }
        Ok(())
    }

    fn read_section(&mut self, tag: [u8; 4], payload: &[u8]) -> Result<(), String> {
        let (samples, full, streamed) = (self.samples, self.full, self.streamed);
        let s = &mut self.s;
        let building_tags = &mut self.building_tags;
        let building_parts = &mut self.building_parts;
        if &tag == GRAPH_TAG {
            s.graph = Some(read_graph(payload)?);
        } else if &tag == LANDUSE_TAG && full && streamed {
            // Decoded per tile when its tiles are there (spec §14 Phase
            // 10 B2).
            s.landuse_index = Some(crate::landuse::LandUseIndex::new_kept(
                payload,
                samples,
                self.keep.as_ref(),
            )?);
        } else if &tag == LANDUSE_TAG && full {
            s.landuse = Some(read_landuse(payload, samples)?);
        } else if &tag == BUILDINGS_TAG && full {
            s.buildings = Some(read_buildings(payload)?);
        } else if &tag == BUILDING_TAGS_TAG && full {
            // Optional styling: a layout this reader does not know
            // is skipped (the houses get their regional defaults).
            match read_building_tags(payload) {
                Ok(t) => *building_tags = Some(t),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == BUILDING_PARTS_TAG && full {
            // Optional (spec §14 Phase 8 T4, v3.26): a newer layout is
            // skipped (the outline buildings are drawn alone).
            match read_building_parts(payload) {
                Ok(p) => *building_parts = Some(p),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == ROUTES_TAG {
            s.routes = read_routes(payload)?;
        } else if &tag == REGION_TAG {
            s.region = Some(read_region(payload)?);
        } else if &tag == BRIDGES_TAG && full {
            s.bridges = Some(read_bridges(payload)?);
        } else if &tag == BRIDGE_RAILS_TAG && full {
            // Optional (decision 2026-12-20): a newer layout is skipped
            // (the railings are drawn full length).
            match read_bridge_rails(payload) {
                Ok(r) => self.bridge_rails = Some(r),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == BRIDGE_SIDES_TAG && full {
            // Optional: a newer layout is skipped (the runs of `BRRL`).
            match read_bridge_sides(payload) {
                Ok(r) => self.bridge_sides = Some(r),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == PROJECTION_TAG {
            s.projection = Some(read_projection(payload)?);
        } else if &tag == TIME_ZONE_TAG {
            let z = std::str::from_utf8(payload)
                .map_err(|_| "time zone id is not UTF-8")?
                .to_owned();
            s.time_zone = Some(z);
        } else if &tag == PALETTE_TAG {
            s.look.palette = Some(read_palette(payload)?);
        } else if &tag == ROOFS_TAG && full {
            s.look.roofs = Some(read_roofs(payload)?);
        } else if &tag == SEASONS_TAG && full {
            s.look.seasons = Some(read_seasons(payload)?);
        } else if &tag == FOREST_TAG && full {
            // Optional (spec §14 Phase 8 T3): a newer layout is skipped (the
            // trees keep the regional leaf mix and the land use's chances).
            match read_forest(payload) {
                Ok(f) => s.look.forest = Some(f),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == crate::tunnels::TUNNELS_TAG {
            // Optional (spec 4.3, v7.22): a newer layout is skipped (the
            // renderer classifies the tunnels from the terrain). Small, so
            // also in skeletons and streamed bases.
            match crate::tunnels::read_tunnels(payload) {
                Ok(t) => s.look.tunnels = Some(t),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == crate::road_layers::ROAD_LAYERS_TAG {
            // Optional (spec 4.6 *Street lamps*, v9.10): a newer layout is
            // skipped (every road reads as layer 0). Small, so also in
            // skeletons and streamed bases.
            match crate::road_layers::read_road_layers(payload) {
                Ok(l) => s.look.road_layers = Some(l),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == crate::water_detail::TAG && full {
            s.look.water_detail = crate::water_detail::read(payload, samples)?;
        } else if &tag == WATER_LINES_TAG && full {
            // Optional (spec 4.6, v6.58): a newer layout is skipped (the
            // rivers are then drawn from the land use's water levels).
            match read_water_lines(payload) {
                Ok(w) => s.look.water_lines = Some(w),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == VEGETATION_TAG && full {
            // Optional (spec §14 Phase 8 T8): a newer layout is skipped (the
            // fields keep the seasons' noise patches, no mapped trees).
            match read_vegetation(payload) {
                Ok(v) => s.look.vegetation = Some(v),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == ORTHO_TAG && full {
            // Optional imagery (spec §14 Phase 8 T7): a newer layout is
            // skipped (the ground keeps its materials and colour map).
            match read_ortho(payload) {
                Ok(o) => s.look.ortho = Some(o),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == OBSTACLES_TAG {
            // Optional (spec §14 Phase 12 K3): a newer layout is skipped
            // (riders in wild mode then only meet buildings, railings and
            // tunnel walls). Small, so also in skeletons and streamed bases.
            match read_obstacles(payload) {
                Ok(o) => s.obstacles = Some(o),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == PLACES_TAG {
            // Optional (spec §4.7, §14 Phase 16 16A): a newer layout is
            // skipped (no place names). Small, so also in skeletons and
            // streamed bases.
            match read_places(payload) {
                Ok(mut p) => {
                    // Landmarks read before keep their place.
                    if let Some(old) = s.places.take() {
                        p.landmarks = old.landmarks;
                    }
                    s.places = Some(p);
                }
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == LANDMARKS_TAG {
            // Optional (spec 4.7, 2.11 Q4): peaks, passes, viewpoints; a
            // newer layout is skipped. Small, so also in skeletons and
            // streamed bases.
            match read_landmarks(payload) {
                Ok(l) => s.places.get_or_insert_with(Places::default).landmarks = l,
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == TRAFFIC_TAG {
            // Optional (spec 14 Phase 18, 18B): a newer layout is skipped
            // ("no traffic data": the implied rules by class). Package-wide
            // (the server and the browser's local server simulate the
            // traffic), so also in skeletons and streamed bases.
            match read_traffic(payload) {
                Ok(t) => s.traffic = Some(t),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == AERO_TAG {
            // Optional (18C): a newer layout is skipped (no aerodromes).
            // Small, so also in skeletons and streamed bases.
            match read_aero(payload) {
                Ok(a) => s.aero = Some(a),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == JUNCTIONS_TAG && full {
            // Optional (spec §4.7, §4.8.8 J2): a newer layout is skipped
            // (the junctions are computed from the graph, the same).
            match read_junctions(payload) {
                Ok(i) => s.junctions.index = Some(std::sync::Arc::new(i)),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == MINI_ROUNDABOUTS_TAG && full {
            // Optional (spec §4.7, §4.8.8 J3): a newer layout is skipped
            // (no discs painted).
            match read_mini_roundabouts(payload) {
                Ok(m) => s.junctions.mini_roundabouts = Some(m),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == STRIP_EDGES_TAG && full {
            // Optional (spec §4.7, §4.8.8 J2): a newer layout is skipped
            // (the strips are matched to their edges by geometry).
            match read_strip_edges(payload) {
                Ok(e) => s.junctions.strip_edges = Some(e),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        } else if &tag == ROAD_SURFACE_TAG && full {
            s.surfaces.extend(read_road_surfaces(payload)?);
        } else if &tag == ROAD_LIT_TAG && full {
            s.lit.extend(read_road_lit(payload)?);
        } else if &tag == ROAD_CONDITION_TAG && full {
            s.condition.extend(read_road_condition(payload)?);
        } else if &tag == ROAD_DRESS_TAG && full {
            match read_road_dress(payload) {
                Ok(dress) => s.dress.extend(dress),
                Err(e) if e.contains("not supported") => {}
                Err(e) => return Err(e),
            }
        }
        // Unknown sections (from newer builders) are skipped.
        Ok(())
    }

    /// The sections, with the buildings' tags and parts applied.
    fn finish(self) -> Sections {
        let mut s = self.s;
        if let (Some(b), Some(t)) = (s.buildings.as_mut(), self.building_tags) {
            apply_building_tags(b, t);
        }
        if let (Some(b), Some(p)) = (s.buildings.as_mut(), self.building_parts) {
            apply_building_parts(b, p);
        }
        if let (Some(b), Some(r)) = (s.bridges.as_mut(), self.bridge_rails) {
            apply_bridge_rails(b, r);
        }
        if let (Some(b), Some(r)) = (s.bridges.as_mut(), self.bridge_sides) {
            apply_bridge_sides(b, r);
        }
        s
    }
}

/// How [`StreamedPackage::from_chunks_with`] decodes a base: the sections
/// it leaves out (their payload stepped over, e.g. the road traffic's
/// `TRFC` in the browser, which shows no road traffic: spec 14 Phase 18
/// Q9 (b)) and who hears of each step.
#[derive(Default)]
pub struct BaseDecode<'a> {
    pub skip: Vec<[u8; 4]>,
    pub log: Option<&'a mut dyn FnMut(String)>,
}

impl BaseDecode<'_> {
    fn say(&mut self, line: String) {
        if let Some(log) = self.log.as_mut() {
            log(line);
        }
    }
}

fn section_mb(len: usize) -> String {
    format!("{:.2} MB", len as f64 / 1e6)
}

/// Which tiles a phone's base keeps, from its road graph and routes
/// ([`StreamedPackage::from_chunks_kept`]).
pub type KeepChooser<'a> = Box<dyn FnOnce(&WorldPackage) -> Option<BTreeSet<TileKey>> + 'a>;

/// A streamed package's base decoded chunk by chunk as the chunks come
/// (spec 14 Phase 10 B7, 10G: the browser fetches the base a few MB at a
/// time and pushes each batch here, so neither the whole base's bytes nor
/// a copy of them is ever in memory – before, Tenerife's 146 MB of chunks
/// were all held while the sections were decoded). The header chunk
/// first ([`BaseDecoder::new`]), then the `sections` and `section …`
/// chunks in file order ([`BaseDecoder::push`]; skipped ones may be
/// missing); each complete section is decoded at once and its bytes
/// dropped. With a `keep` chooser (a phone's course) the tiles are chosen
/// from the road graph and the routes – the package's first sections –
/// before the first other section, which is then cut as soon as it is
/// decoded.
pub struct BaseDecoder<'a, 'b> {
    head: PackageHead,
    buf: Vec<u8>,
    pos: usize,
    count: Option<u32>,
    read: u32,
    reader: SectionReader,
    keep: Option<KeepChooser<'a>>,
    kept: Option<BTreeSet<TileKey>>,
    /// The graph, moved out of the reader when the tiles were chosen.
    graph: Option<Arc<RoadGraph>>,
    /// A land-use section being indexed as its bytes come: the payload
    /// bytes still to come, its size and the index so far (10G: never the
    /// whole section held, [`crate::landuse::LandUseStream`]).
    luse: Option<(usize, usize, crate::landuse::LandUseStream)>,
    /// A per-tile section (`SEAS`, `WATR`, `WDET`) being cut to the kept tiles as
    /// its bytes come ([`TileRecordFilter`]).
    filter: Option<(usize, TileRecordFilter)>,
    decode: &'a mut BaseDecode<'b>,
}

/// The per-tile sections a phone's base cuts to its course as their
/// bytes come (10G: Tenerife's seasonal tints are 23 MB, its water lines
/// 17 MB): the header kept, each tile's record kept or dropped as soon as
/// it is complete, the kept ones decoded at the end as a smaller payload.
pub const FILTERED_SECTIONS: &[&[u8; 4]] =
    &[SEASONS_TAG, WATER_LINES_TAG, crate::water_detail::TAG];

/// One [`FILTERED_SECTIONS`] section cut to `keep` as it comes.
pub struct TileRecordFilter {
    tag: [u8; 4],
    keep: BTreeSet<TileKey>,
    pending: Vec<u8>,
    /// The kept payload: the header, the record count (patched at the end)
    /// and the kept records.
    out: Vec<u8>,
    /// Where the record count is in `out`, the records and those seen.
    count_at: Option<usize>,
    count: u32,
    seen: u32,
    kept: u32,
    /// `SEAS`: the number of seasonal maps a tile has.
    maps: usize,
}

impl TileRecordFilter {
    pub fn new(tag: [u8; 4], keep: BTreeSet<TileKey>) -> Self {
        Self {
            tag,
            keep,
            pending: Vec::new(),
            out: Vec::new(),
            count_at: None,
            count: 0,
            seen: 0,
            kept: 0,
            maps: 0,
        }
    }

    /// The header's length up to the record count (`None`: more bytes
    /// needed), and for `SEAS` the maps per tile.
    fn header_len(&self, b: &[u8]) -> Option<(usize, usize)> {
        if &self.tag == WATER_LINES_TAG || &self.tag == crate::water_detail::TAG {
            return (!b.is_empty()).then_some((1, 0));
        }
        // SEAS: version u32, cells u32, source u8, count u8, then per
        // season: season u8, four u16, the means' count u8 and 4 bytes each.
        let count = *b.get(9)? as usize;
        let mut at = 10;
        for _ in 0..count {
            let means = *b.get(at + 9)? as usize;
            at += 10 + 4 * means;
        }
        (b.len() >= at).then_some((at, count))
    }

    /// The length of the record at the start of `b` (`None`: more bytes
    /// needed).
    fn record_len(&self, b: &[u8]) -> Option<usize> {
        let u32_at = |at: usize| -> Option<usize> {
            b.get(at..at + 4)
                .map(|s| u32::from_le_bytes(s.try_into().expect("4 bytes")) as usize)
        };
        let mut at = 8;
        if &self.tag == crate::water_detail::TAG {
            at = 12usize.checked_add(u32_at(8)?)?;
        } else if &self.tag == WATER_LINES_TAG {
            let lines = u32_at(at)?;
            at += 4;
            for _ in 0..lines {
                let points = u32_at(at + 2)?;
                at = at.checked_add(6)?.checked_add(points.checked_mul(16)?)?;
            }
        } else {
            for _ in 0..self.maps {
                let n = u32_at(at)?;
                at = at.checked_add(4)?.checked_add(n)?;
            }
        }
        (b.len() >= at).then_some(at)
    }

    /// The next bytes of the section's payload.
    pub fn push(&mut self, data: &[u8]) -> Result<(), String> {
        // A future WDET layout may even have a different record
        // envelope. Discard its payload without buffering it.
        if &self.tag == crate::water_detail::TAG
            && self.count_at.is_none()
            && let Some(&v) = self.out.first().or(self.pending.first()).or(data.first())
            && v != crate::water_detail::VERSION
        {
            if self.out.is_empty() {
                self.out.push(v);
            }
            return Ok(());
        }
        self.pending.extend_from_slice(data);
        let mut pos = 0;
        if self.count_at.is_none() {
            let Some((len, maps)) = self.header_len(&self.pending) else {
                return Ok(());
            };
            if self.pending.len() < len + 4 {
                return Ok(());
            }
            self.maps = maps;
            self.out.extend_from_slice(&self.pending[..len + 4]);
            self.count_at = Some(len);
            self.count =
                u32::from_le_bytes(self.pending[len..len + 4].try_into().expect("4 bytes"));
            pos = len + 4;
        }
        while self.seen < self.count {
            if &self.tag == crate::water_detail::TAG
                && let Some(len) = self.pending.get(pos + 8..pos + 12)
                && u32::from_le_bytes(len.try_into().expect("4 bytes")) as usize
                    > crate::water_detail::MAX_RECORD_BYTES
            {
                return Err("oversized WDET record".into());
            }
            let Some(n) = self.record_len(&self.pending[pos..]) else {
                break;
            };
            let rec = &self.pending[pos..pos + n];
            let key = TileKey {
                x: i32::from_le_bytes(rec[..4].try_into().expect("4 bytes")),
                z: i32::from_le_bytes(rec[4..8].try_into().expect("4 bytes")),
            };
            if self.keep.contains(&key) {
                self.out.extend_from_slice(rec);
                self.kept += 1;
            }
            pos += n;
            self.seen += 1;
        }
        self.pending.drain(..pos);
        Ok(())
    }

    /// The kept payload (decoded like the whole section), once the whole
    /// payload was pushed.
    pub fn finish(mut self) -> Result<Vec<u8>, String> {
        if &self.tag == crate::water_detail::TAG && self.out.len() == 1 {
            return Ok(self.out);
        }
        let name = String::from_utf8_lossy(&self.tag).into_owned();
        let Some(at) = self.count_at else {
            return Err(format!("section {name} truncated"));
        };
        if self.seen != self.count || !self.pending.is_empty() {
            return Err(format!("section {name} truncated or with trailing bytes"));
        }
        self.out[at..at + 4].copy_from_slice(&self.kept.to_le_bytes());
        Ok(self.out)
    }
}

impl<'a, 'b> BaseDecoder<'a, 'b> {
    /// From the `header` chunk.
    pub fn new(
        header: &[u8],
        keep: Option<KeepChooser<'a>>,
        decode: &'a mut BaseDecode<'b>,
    ) -> Result<Self, String> {
        let mut r = Bytes::new(header);
        let head = read_head(&mut r)?;
        r.finish("package header")?;
        let reader = SectionReader::new(head.samples, true, true);
        Ok(Self {
            head,
            buf: Vec::new(),
            pos: 0,
            count: None,
            read: 0,
            reader,
            keep,
            kept: None,
            graph: None,
            luse: None,
            filter: None,
            decode,
        })
    }

    /// The next chunk (in file order): its complete sections are decoded
    /// now, a section that goes on in the next chunk waits for it.
    pub fn push(&mut self, chunk: Vec<u8>) -> Result<(), String> {
        if self.head.version < 2 {
            if !chunk.is_empty() {
                return Err("a version 1 package has no sections".into());
            }
            return Ok(());
        }
        if self.pos == self.buf.len() {
            // The usual case: sections end at chunk ends.
            self.buf = chunk;
        } else {
            self.buf.drain(..self.pos);
            self.buf.reserve_exact(chunk.len());
            self.buf.extend_from_slice(&chunk);
            drop(chunk);
        }
        self.pos = 0;
        let buf = std::mem::take(&mut self.buf);
        let r = self.sections(&buf);
        self.buf = buf;
        if self.pos == self.buf.len() {
            // Read: freed now, not with the next chunk.
            self.buf = Vec::new();
            self.pos = 0;
        }
        r
    }

    fn sections(&mut self, buf: &[u8]) -> Result<(), String> {
        loop {
            let avail = &buf[self.pos..];
            if let Some((left, size, st)) = self.luse.as_mut() {
                let n = avail.len().min(*left);
                st.push(&avail[..n])?;
                *left -= n;
                self.pos += n;
                if *left > 0 {
                    return Ok(());
                }
                let size = *size;
                let (_, _, st) = self.luse.take().expect("matched above");
                self.reader.s.landuse_index = Some(st.finish()?);
                self.decode.say(format!(
                    "section LUSE ({}) decoded as it came",
                    section_mb(size)
                ));
                self.read += 1;
                continue;
            }
            if let Some((left, f)) = self.filter.as_mut() {
                let n = avail.len().min(*left);
                f.push(&avail[..n])?;
                *left -= n;
                self.pos += n;
                if *left > 0 {
                    return Ok(());
                }
                let (_, f) = self.filter.take().expect("matched above");
                let tag = f.tag;
                let payload = f.finish()?;
                self.reader.section(tag, &payload)?;
                self.decode.say(format!(
                    "section {} cut to the kept tiles as it came ({} kept)",
                    String::from_utf8_lossy(&tag),
                    section_mb(payload.len())
                ));
                self.read += 1;
                continue;
            }
            let Some(count) = self.count else {
                if avail.len() < 4 {
                    return Ok(());
                }
                self.count = Some(u32::from_le_bytes(avail[..4].try_into().expect("4 bytes")));
                self.pos += 4;
                continue;
            };
            if avail.is_empty() {
                return Ok(());
            }
            if self.read >= count {
                return Err("trailing bytes in the package sections".into());
            }
            if avail.len() < 12 {
                return Ok(());
            }
            let tag: [u8; 4] = avail[..4].try_into().expect("4 bytes");
            let len = u64::from_le_bytes(avail[4..12].try_into().expect("8 bytes"));
            let len = usize::try_from(len).map_err(|_| "section too large")?;
            if avail.len() - 12 < len {
                if &tag == LANDUSE_TAG
                    && self.reader.full
                    && self.reader.streamed
                    && !self.decode.skip.contains(&tag)
                {
                    // Indexed as it comes (the browser pushes a big chunk
                    // in slices).
                    self.choose_tiles();
                    let st = crate::landuse::LandUseStream::new(
                        self.head.samples,
                        self.reader.keep.clone(),
                    );
                    self.luse = Some((len, len, st));
                    self.pos += 12;
                    continue;
                }
                if FILTERED_SECTIONS.contains(&&tag) && !self.decode.skip.contains(&tag) {
                    self.choose_tiles();
                    if let Some(keep) = self.reader.keep.clone() {
                        self.filter = Some((len, TileRecordFilter::new(tag, keep)));
                        self.pos += 12;
                        continue;
                    }
                }
                return Ok(());
            }
            self.section(tag, &avail[12..12 + len])?;
            self.pos += 12 + len;
            self.read += 1;
        }
    }

    fn section(&mut self, tag: [u8; 4], payload: &[u8]) -> Result<(), String> {
        let name = String::from_utf8_lossy(&tag).into_owned();
        if self.decode.skip.contains(&tag) {
            self.decode.say(format!(
                "section {name} ({}) not needed here: skipped",
                section_mb(payload.len())
            ));
            return Ok(());
        }
        if &tag != GRAPH_TAG && &tag != ROUTES_TAG {
            self.choose_tiles();
        }
        self.reader.section(tag, payload)?;
        self.decode.say(format!(
            "section {name} ({}) decoded",
            section_mb(payload.len())
        ));
        Ok(())
    }

    /// The phone's tiles, from the graph and the routes read so far (once).
    fn choose_tiles(&mut self) {
        let Some(keep) = self.keep.take() else {
            return;
        };
        self.graph = self.reader.s.graph.take().map(Arc::new);
        let mut mini = Sections {
            routes: self.reader.s.routes.clone(),
            ..Sections::default()
        }
        .into_package(self.head.clone(), BTreeMap::new());
        mini.graph = self.graph.clone();
        self.kept = keep(&mini);
        drop(mini);
        if let Some(k) = &self.kept {
            self.decode
                .say(format!("the per-tile parts kept for {} tiles", k.len()));
            self.reader.s.trim(k);
        }
        self.reader.keep = self.kept.clone();
    }

    /// The package's base, once every chunk was pushed.
    pub fn finish(mut self) -> Result<StreamedPackage, String> {
        if self.pos < self.buf.len() || self.luse.is_some() || self.filter.is_some() {
            return Err("package truncated".into());
        }
        if self.head.version >= 2 && self.count.is_none() {
            return Err("package truncated".into());
        }
        self.choose_tiles();
        let kept = self.kept.take();
        let graph = self.graph.take();
        let mut p = StreamedPackage::of_sections(self.head, self.reader.finish());
        if graph.is_some() {
            p.base.graph = graph;
        }
        if let Some(k) = &kept {
            // The sections are cut; the base's own copy of what it shares
            // (a no-op but for the map types cut by `cut`).
            p.keep_tiles(k);
        }
        Ok(p)
    }
}

/// Sections a streaming client does not fetch with the base (spec §14
/// Phase 8 T7, Phase 10 B2): the orthophoto corridor (`ORTC`) is tens to
/// hundreds of MB in one chunk, more than the browser should load before
/// the first tile; streamed packages are drawn without it (the desktop
/// reads each resident tile's part from the file, 4.7.4 S-1). The stored
/// junctions (`JNCT`, 4.8.8 J2) are **not** skipped (decision of the user,
/// 2026-12-05, 4.7.4 S-1): both apps draw the junction surfaces built
/// beforehand, streamed with the base, and build none at runtime.
pub const STREAM_SKIPPED_SECTIONS: &[&[u8; 4]] = &[ORTHO_TAG];

/// A package streamed in chunks (spec §4.5, §4.7; the browser app, spec
/// §14 Phase 10 B2): the `header` chunk and the sections are decoded once,
/// the tiles one by one as they arrive (each chunk verified by the caller
/// against the manifest first). [`StreamedPackage::package`] puts the
/// tiles that are there into a [`WorldPackage`] equal to the one
/// [`WorldPackage::from_bytes`] gives with those tiles, [`WorldPackage::cut`]
/// to them and their neighbours.
#[derive(Debug, Clone)]
pub struct StreamedPackage {
    pub head: PackageHead,
    /// The package without tiles (graph, routes, land use, buildings …).
    base: WorldPackage,
    surfaces: BTreeMap<TileKey, Vec<RoadSurface>>,
    dress: BTreeMap<TileKey, Vec<RoadDress>>,
    lit: BTreeMap<TileKey, Vec<RoadLit>>,
    condition: BTreeMap<TileKey, Vec<RoadCondition>>,
    /// The land use, decoded per tile for [`StreamedPackage::package`]
    /// (the base has none).
    landuse: Option<crate::landuse::LandUseIndex>,
    /// Each tile chunk carries the tile's own details after its record
    /// (spec 4.7.4 Q11 (a): a grid zone whose graph blocks hold only the
    /// road network – the land use, buildings, road looks and strip edges
    /// come with each tile, [`StreamedPackage::arrive_tile`]).
    tile_details: bool,
    /// The base graph's fingerprint and its edges by stable id (the strip
    /// edges of an arriving tile, `RDGI`), made once per graph.
    edge_ids: Option<Arc<(u64, std::collections::HashMap<u64, u32>)>>,
}

impl StreamedPackage {
    /// From the `header` chunk and, for version 2, the bytes from the
    /// `sections` chunk to the end of the file (the `section …` chunks in
    /// file order; optional ones such as [`STREAM_SKIPPED_SECTIONS`] may be
    /// left out).
    pub fn from_parts(header: &[u8], sections: &[u8]) -> Result<Self, String> {
        Self::from_parts_without(header, sections, &[])
    }

    /// [`Self::from_parts`] with the sections of `skip` left undecoded.
    pub fn from_parts_without(
        header: &[u8],
        sections: &[u8],
        skip: &[[u8; 4]],
    ) -> Result<Self, String> {
        let mut r = Bytes::new(header);
        let head = read_head(&mut r)?;
        r.finish("package header")?;
        let s = if head.version >= 2 {
            let mut r = Bytes::new(sections);
            let s = read_sections(&mut r, head.samples, true, true, skip)?;
            r.finish("package sections")?;
            s
        } else {
            if !sections.is_empty() {
                return Err("a version 1 package has no sections".into());
            }
            Sections::default()
        };
        Ok(Self::of_sections(head, s))
    }

    /// [`StreamedPackage::from_parts`] over the chunks from `sections` on
    /// (in file order) without joining them into one buffer first: each
    /// chunk is decoded and dropped in turn (spec 14 Phase 10 B7, the
    /// iPhone's memory, v5.42 – the joined copy of Tenerife's base was
    /// 146 MB more at the start, and the wasm memory keeps its peak). A
    /// section split over chunks is joined on its own.
    pub fn from_chunks(
        header: &[u8],
        chunks: impl IntoIterator<Item = Vec<u8>>,
    ) -> Result<Self, String> {
        Self::decode_chunks(header, chunks, &mut BaseDecode::default())
    }

    /// [`StreamedPackage::from_chunks`] with [`BaseDecode`]'s skipped
    /// sections and log.
    pub fn from_chunks_decoded(
        header: &[u8],
        chunks: impl IntoIterator<Item = Vec<u8>>,
        decode: &mut BaseDecode<'_>,
    ) -> Result<Self, String> {
        Self::decode_chunks(header, chunks, decode)
    }

    /// [`StreamedPackage::from_chunks`] keeping the per-tile parts only
    /// for the tiles `keep` chooses from the package's road graph and
    /// routes (a phone's course, spec 14 Phase 10 B7, v5.42): the graph
    /// and the routes are read first, then every other section is cut as
    /// soon as it is decoded – the whole base (Tenerife: 250 MB) is never
    /// in memory at once. `keep` returning `None` keeps everything. Equal
    /// to [`StreamedPackage::from_chunks`] then
    /// [`StreamedPackage::keep_tiles`].
    pub fn from_chunks_kept(
        header: &[u8],
        chunks: Vec<Vec<u8>>,
        keep: impl FnOnce(&WorldPackage) -> Option<BTreeSet<TileKey>>,
    ) -> Result<Self, String> {
        let mut decode = BaseDecode::default();
        Self::from_chunks_with(header, chunks, keep, &mut decode)
    }

    /// [`StreamedPackage::from_chunks_kept`] with the sections of
    /// `decode.skip` left undecoded and `decode.log` told of each step
    /// (the browser's page log, spec 14 Phase 10, 10G *Bisecting a
    /// phone's crash*: the last stage before a phone closed the page).
    pub fn from_chunks_with<'a, 'b>(
        header: &[u8],
        chunks: impl IntoIterator<Item = Vec<u8>>,
        keep: impl FnOnce(&WorldPackage) -> Option<BTreeSet<TileKey>> + 'a,
        decode: &'a mut BaseDecode<'b>,
    ) -> Result<Self, String> {
        let mut d = BaseDecoder::new(header, Some(Box::new(keep)), decode)?;
        for c in chunks {
            d.push(c)?;
        }
        d.finish()
    }

    fn decode_chunks(
        header: &[u8],
        chunks: impl IntoIterator<Item = Vec<u8>>,
        decode: &mut BaseDecode<'_>,
    ) -> Result<Self, String> {
        let mut d = BaseDecoder::new(header, None, decode)?;
        for c in chunks {
            d.push(c)?;
        }
        d.finish()
    }

    fn of_sections(head: PackageHead, mut s: Sections) -> Self {
        let surfaces = s.surfaces.iter().cloned().collect();
        let dress = s.dress.iter().cloned().collect();
        let lit = s.lit.iter().cloned().collect();
        let condition = s.condition.iter().cloned().collect();
        let landuse = s.landuse_index.take();
        let base = s.into_package(head.clone(), BTreeMap::new());
        Self {
            base,
            head,
            surfaces,
            dress,
            lit,
            condition,
            landuse,
            tile_details: false,
            edge_ids: None,
        }
    }

    /// Keeps the per-tile parts of the base (buildings, bridges, roofs,
    /// seasons, forest, vegetation, obstacles, the encoded land use, the
    /// road surfaces, dress, lights and condition) only for the tiles in
    /// `keep`; the road graph, routes and places stay whole. A phone keeps
    /// them along its course only (spec 14 Phase 10 B7, the iPhone's
    /// memory, v5.42: Tenerife's base is 250 MB decoded, most of it
    /// per-tile parts of tiles the ride never comes near).
    pub fn keep_tiles(&mut self, keep: &BTreeSet<TileKey>) {
        let cut = self.base.cut(keep);
        self.base = cut;
        self.surfaces.retain(|k, _| keep.contains(k));
        self.dress.retain(|k, _| keep.contains(k));
        self.lit.retain(|k, _| keep.contains(k));
        self.condition.retain(|k, _| keep.contains(k));
        if let Some(l) = self.landuse.as_mut() {
            l.retain(keep);
        }
    }

    /// The package without its tiles (and without its land use: that is
    /// kept encoded, [`StreamedPackage::land_use`]).
    pub fn base(&self) -> &WorldPackage {
        &self.base
    }

    /// The encoded land use (section `LUSE`), if the package has one.
    pub fn land_use(&self) -> Option<&crate::landuse::LandUseIndex> {
        self.landuse.as_ref()
    }

    /// Moves the package out, leaving one without per-tile parts (the
    /// graph and the package-wide parts shared): the decoded base is held
    /// once, by whoever serves its tiles (the desktop, spec 4.7.4 S-1 –
    /// a clone of Tenerife's base is 250 MB more at the start).
    pub fn take(&mut self) -> Self {
        let hollow = Self {
            head: self.head.clone(),
            base: self.base.cut(&BTreeSet::new()),
            surfaces: BTreeMap::new(),
            dress: BTreeMap::new(),
            lit: BTreeMap::new(),
            condition: BTreeMap::new(),
            landuse: None,
            tile_details: self.tile_details,
            edge_ids: self.edge_ids.clone(),
        };
        std::mem::replace(self, hollow)
    }

    /// Decodes one `tile X,Z` chunk, with its road surfaces and dress.
    /// A chunk that carries its tile's details (spec 4.7.4 Q11 (a)) gets
    /// its road looks from them; nothing is kept
    /// ([`StreamedPackage::arrive_tile`] keeps the details).
    pub fn read_tile(&self, bytes: &[u8]) -> Result<Tile, String> {
        let (mut tile, rest) = self.split_chunk(bytes)?;
        match rest {
            Some(sect) => {
                let (d, _) = self.tile_details_of(sect, &[])?;
                Self::apply_looks(&d, &mut tile)?;
            }
            None => Self::apply_looks(self, &mut tile)?,
        }
        Ok(tile)
    }

    /// The package with these tiles (spec §14 Phase 10 B2, the memory per
    /// resident tile): what is kept per tile – land use, buildings,
    /// bridges, obstacles, roof colours, seasonal maps, forest, vegetation
    /// – only for the tiles and the ring around them ([`resident_cut`]),
    /// everything else of the base as it is (the road graph shared). A
    /// tile's meshes read only their tile and its neighbours, so they come
    /// out as from the whole file; a version of streamed Tenerife takes a
    /// few MB instead of a copy of the base's 320 MB.
    pub fn package(&self, tiles: impl IntoIterator<Item = Tile>) -> WorldPackage {
        let tiles: BTreeMap<TileKey, Tile> = tiles.into_iter().map(|t| (t.key, t)).collect();
        let keep = resident_cut(tiles.keys().copied());
        let mut p = self.base.cut(&keep);
        // The land use of those tiles, decoded. The sea (the far
        // terrain's, spec §4.6) is known from all tiles' water: one tile of
        // the package with sea keeps it known.
        if let Some(index) = &self.landuse {
            let sea = index.sea_tile.filter(|k| !keep.contains(k));
            p.landuse = Some(index.land_use(keep.iter().copied().chain(sea)));
        }
        p.tiles = tiles;
        p
    }

    /// [`StreamedPackage::package`] with the orthophoto corridor of the
    /// given tiles (spec 4.7.4 S-1: the desktop reads a resident tile's
    /// part of `ORTC` from the package file with the tile, never the whole
    /// section): `head` is the corridor's header ([`crate::ortho::
    /// OrthoCorridor`] without tiles).
    pub fn package_with_ortho(
        &self,
        tiles: impl IntoIterator<Item = Tile>,
        head: Option<&crate::ortho::OrthoCorridor>,
        ortho: impl IntoIterator<Item = (TileKey, crate::ortho::OrthoTile)>,
    ) -> WorldPackage {
        let mut p = self.package(tiles);
        if let Some(h) = head {
            let mut c = crate::ortho::OrthoCorridor {
                tiles: BTreeMap::new(),
                ..h.clone()
            };
            c.tiles.extend(ortho);
            p.look.ortho = Some(c);
        }
        p
    }

    /// The tile chunk's heights only, every `stride`-th sample of each
    /// side (no roads): a tile of the coarse far level (spec 4.7.4 S-1).
    pub fn read_coarse_tile(&self, bytes: &[u8], stride: usize) -> Result<Tile, String> {
        let (full, _) = self.split_chunk(bytes)?;
        Ok(coarse_tile(&full, self.head.samples, stride))
    }

    /// The package the far terrain is drawn from (spec 4.5 *Far terrain*,
    /// 4.7.4 S-1): every tile of the package as a coarse tile of
    /// `samples` (from [`StreamedPackage::read_coarse_tile`]) with what the
    /// far meshes read per tile – the land use, forest, seasonal maps and
    /// vegetation – and the package-wide look; no road graph, buildings or
    /// obstacles. Its far meshes are the full package's
    /// ([`coarse_stride`]).
    pub fn far_package(&self, tiles: BTreeMap<TileKey, Tile>, samples: u32) -> WorldPackage {
        let b = &self.base;
        let look = &b.look;
        WorldPackage {
            name: b.name.clone(),
            origin: b.origin,
            tile_size_m: b.tile_size_m,
            samples,
            landuse: self
                .landuse
                .as_ref()
                .map(|index| index.land_use(tiles.keys().copied().chain(index.sea_tile))),
            tiles,
            graph: None,
            buildings: None,
            bridges: None,
            routes: Vec::new(),
            region: b.region.clone(),
            time_zone: b.time_zone.clone(),
            look: RegionLook {
                palette: look.palette.clone(),
                seasons: look.seasons.clone(),
                forest: look.forest.clone(),
                vegetation: look.vegetation.clone(),
                ..RegionLook::default()
            },
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: b.projection,
        }
    }
}

/// The samples of a package grid kept by a coarse tile: the far terrain's
/// own stride (`samples` per side, 100 m at 1 km tiles), so the far meshes
/// of the coarse tiles are those of the full ones. Returns (stride,
/// coarse samples per side).
pub fn coarse_stride(samples: u32, spacing_m: f64, far_spacing_m: f64) -> (usize, u32) {
    let cells = samples.max(2) as usize - 1;
    let want = ((far_spacing_m / spacing_m).round() as usize).clamp(1, cells);
    let stride = (1..=want)
        .rev()
        .find(|d| cells.is_multiple_of(*d))
        .unwrap_or(1);
    (stride, (cells / stride + 1) as u32)
}

/// `tile` (of `samples` per side) with every `stride`-th height and no
/// roads.
pub fn coarse_tile(tile: &Tile, samples: u32, stride: usize) -> Tile {
    let n = samples as usize;
    let stride = stride.max(1);
    let m = (n - 1) / stride + 1;
    let mut heights = Vec::with_capacity(m * m);
    for k in 0..m {
        for i in 0..m {
            heights.push(tile.heights[(k * stride).min(n - 1) * n + (i * stride).min(n - 1)]);
        }
    }
    Tile {
        key: tile.key,
        heights,
        roads: Vec::new(),
    }
}

/// The tiles whose per-tile parts a streamed package's version keeps
/// ([`StreamedPackage::package`]): the given ones and the ring of 8
/// around each (a tile's meshes look at its neighbours' buildings,
/// bridges and land use near the border).
pub fn resident_cut(tiles: impl IntoIterator<Item = TileKey>) -> BTreeSet<TileKey> {
    let mut keep = BTreeSet::new();
    for k in tiles {
        for dz in -1..=1 {
            for dx in -1..=1 {
                keep.insert(TileKey {
                    x: k.x + dx,
                    z: k.z + dz,
                });
            }
        }
    }
    keep
}

/// The entries of a per-tile map for `keep`.
fn cut_map<T: Clone>(m: &BTreeMap<TileKey, T>, keep: &BTreeSet<TileKey>) -> BTreeMap<TileKey, T> {
    if m.len() <= keep.len() {
        return m
            .iter()
            .filter(|(k, _)| keep.contains(k))
            .map(|(k, v)| (*k, v.clone()))
            .collect();
    }
    keep.iter()
        .filter_map(|k| m.get(k).map(|v| (*k, v.clone())))
        .collect()
}

impl WorldPackage {
    /// A package with `p`'s name, origin, tile size and samples and
    /// nothing else.
    pub fn empty_like(p: &WorldPackage) -> WorldPackage {
        WorldPackage {
            name: p.name.clone(),
            origin: p.origin,
            tile_size_m: p.tile_size_m,
            samples: p.samples,
            tiles: BTreeMap::new(),
            graph: None,
            landuse: None,
            buildings: None,
            bridges: None,
            routes: Vec::new(),
            region: None,
            time_zone: None,
            look: RegionLook::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        }
    }

    /// Removes tile `key` and its per-tile parts (those [`WorldPackage::cut`]
    /// keeps per tile, and the tile's strip edges); the package-wide parts
    /// stay. Every field is named, so a new part has to say whether it is
    /// kept per tile.
    pub fn remove_tile_parts(&mut self, key: TileKey) {
        let WorldPackage {
            name: _,
            origin: _,
            tile_size_m: _,
            samples: _,
            tiles,
            graph: _,
            landuse,
            buildings,
            bridges,
            routes: _,
            region: _,
            time_zone: _,
            look,
            obstacles,
            places: _,
            junctions,
            traffic: _,
            aero: _,
            projection: _,
        } = self;
        tiles.remove(&key);
        if let Some(l) = landuse {
            l.tiles.remove(&key);
        }
        if let Some(b) = buildings {
            b.remove(&key);
        }
        if let Some(b) = bridges {
            b.remove(&key);
        }
        let RegionLook {
            palette: _,
            roofs,
            seasons,
            ortho,
            forest,
            vegetation,
            water_lines,
            water_detail,
            tunnels: _,
            road_layers: _,
        } = look;
        if let Some(r) = roofs {
            r.remove(&key);
        }
        if let Some(s) = seasons {
            s.tiles.remove(&key);
        }
        if let Some(o) = ortho {
            o.tiles.remove(&key);
        }
        if let Some(f) = forest {
            f.tiles.remove(&key);
        }
        if let Some(v) = vegetation {
            v.tiles.remove(&key);
        }
        water_detail.remove(&key);
        if let Some(w) = water_lines {
            w.tiles.remove(&key);
        }
        if let Some(o) = obstacles {
            o.tiles.remove(&key);
        }
        if let Some(j) = junctions
            && j.strip_edges
                .as_ref()
                .is_some_and(|s| s.tiles.contains_key(&key))
        {
            let j = Arc::make_mut(j);
            if let Some(s) = j.strip_edges.as_mut() {
                s.tiles.remove(&key);
            }
        }
    }

    /// This package with its tiles and per-tile parts only for `keep`, the
    /// package-wide parts as they are and the road graph shared (see
    /// [`StreamedPackage::package`]). Every field is named, so a new part
    /// has to say whether it is kept per tile.
    pub fn cut(&self, keep: &BTreeSet<TileKey>) -> WorldPackage {
        let look = &self.look;
        WorldPackage {
            name: self.name.clone(),
            origin: self.origin,
            tile_size_m: self.tile_size_m,
            samples: self.samples,
            tiles: cut_map(&self.tiles, keep),
            graph: self.graph.clone(),
            landuse: self.landuse.as_ref().map(|l| LandUse {
                cells: l.cells,
                tiles: cut_map(&l.tiles, keep),
            }),
            buildings: self.buildings.as_ref().map(|b| cut_map(b, keep)),
            bridges: self.bridges.as_ref().map(|b| cut_map(b, keep)),
            routes: self.routes.clone(),
            region: self.region.clone(),
            time_zone: self.time_zone.clone(),
            look: RegionLook {
                palette: look.palette.clone(),
                roofs: look.roofs.as_ref().map(|r| cut_map(r, keep)),
                seasons: look.seasons.as_ref().map(|s| crate::look::SeasonalTints {
                    cells: s.cells,
                    source: s.source,
                    seasons: s.seasons.clone(),
                    class_means: s.class_means.clone(),
                    tiles: cut_map(&s.tiles, keep),
                }),
                // Not streamed (`STREAM_SKIPPED_SECTIONS`): kept whole.
                ortho: look.ortho.clone(),
                forest: look.forest.as_ref().map(|f| crate::forest::ForestCover {
                    cells: f.cells,
                    sources: f.sources.clone(),
                    tiles: cut_map(&f.tiles, keep),
                }),
                vegetation: look
                    .vegetation
                    .as_ref()
                    .map(|v| crate::vegetation::Vegetation {
                        cells: v.cells,
                        sources: v.sources.clone(),
                        tiles: cut_map(&v.tiles, keep),
                    }),
                water_detail: cut_map(&look.water_detail, keep),
                water_lines: look
                    .water_lines
                    .as_ref()
                    .map(|w| crate::water_lines::WaterLines {
                        tiles: cut_map(&w.tiles, keep),
                    }),
                // Package-wide: kept whole.
                tunnels: look.tunnels.clone(),
                road_layers: look.road_layers.clone(),
            },
            obstacles: self.obstacles.as_ref().map(|o| Obstacles {
                tree_side: o.tree_side,
                tiles: cut_map(&o.tiles, keep),
            }),
            places: self.places.clone(),
            junctions: self.junctions.clone(),
            // Package-wide: kept whole.
            traffic: self.traffic.clone(),
            aero: self.aero.clone(),
            projection: self.projection,
        }
    }
}

impl WorldPackage {
    /// Adds the parts of `other` – another part of the same package cut on
    /// the grid (spec 4.7.4 S-3a, [`crate::grid::assemble`]): its tiles and
    /// per-tile parts, routes, places, junction rules, traffic and tunnel
    /// sections; the package constants (projection, time zone, palette,
    /// region) are kept from `self` (a different region is added as more
    /// rings). The road graph is the caller's (the blocks' graphs are
    /// joined on their own). Every field is named, so a new part has to
    /// say how it joins.
    pub fn absorb(&mut self, other: WorldPackage) {
        fn add<K: Ord, V>(a: &mut Option<BTreeMap<K, V>>, b: Option<BTreeMap<K, V>>) {
            match (a.as_mut(), b) {
                (Some(x), Some(y)) => x.extend(y),
                (None, y) => *a = y,
                (_, None) => {}
            }
        }
        let WorldPackage {
            name: _,
            origin: _,
            tile_size_m: _,
            samples: _,
            tiles,
            graph: _,
            landuse,
            buildings,
            bridges,
            routes,
            region,
            time_zone,
            look,
            obstacles,
            places,
            junctions,
            traffic,
            aero,
            projection,
        } = other;
        self.tiles.extend(tiles);
        match (self.landuse.as_mut(), landuse) {
            (Some(a), Some(b)) => a.tiles.extend(b.tiles),
            (None, b) => self.landuse = b,
            _ => {}
        }
        add(&mut self.buildings, buildings);
        add(&mut self.bridges, bridges);
        self.routes.extend(routes);
        match (self.region.as_mut(), region) {
            (Some(a), Some(b)) if *a != b => {
                a.south = a.south.min(b.south);
                a.west = a.west.min(b.west);
                a.north = a.north.max(b.north);
                a.east = a.east.max(b.east);
                a.outer.extend(b.outer);
                a.holes.extend(b.holes);
            }
            (None, b) => self.region = b,
            _ => {}
        }
        if self.time_zone.is_none() {
            self.time_zone = time_zone;
        }
        let RegionLook {
            palette,
            roofs,
            seasons,
            ortho,
            forest,
            vegetation,
            water_lines,
            water_detail,
            tunnels,
            road_layers,
        } = look;
        let me = &mut self.look;
        if me.palette.is_none() {
            me.palette = palette;
        }
        add(&mut me.roofs, roofs);
        match (me.seasons.as_mut(), seasons) {
            (Some(a), Some(b)) => a.tiles.extend(b.tiles),
            (None, b) => me.seasons = b,
            _ => {}
        }
        match (me.ortho.as_mut(), ortho) {
            (Some(a), Some(b)) => a.tiles.extend(b.tiles),
            (None, b) => me.ortho = b,
            _ => {}
        }
        match (me.forest.as_mut(), forest) {
            (Some(a), Some(b)) => a.tiles.extend(b.tiles),
            (None, b) => me.forest = b,
            _ => {}
        }
        match (me.vegetation.as_mut(), vegetation) {
            (Some(a), Some(b)) => a.tiles.extend(b.tiles),
            (None, b) => me.vegetation = b,
            _ => {}
        }
        me.water_detail.extend(water_detail);
        match (me.water_lines.as_mut(), water_lines) {
            (Some(a), Some(b)) => a.tiles.extend(b.tiles),
            (None, b) => me.water_lines = b,
            _ => {}
        }
        match (me.tunnels.as_mut(), tunnels) {
            (Some(a), Some(b)) => a.edges.extend(b.edges),
            (None, b) => me.tunnels = b,
            _ => {}
        }
        match (me.road_layers.as_mut(), road_layers) {
            (Some(a), Some(b)) => a.edges.extend(b.edges),
            (None, b) => me.road_layers = b,
            _ => {}
        }
        match (self.obstacles.as_mut(), obstacles) {
            (Some(a), Some(b)) => a.tiles.extend(b.tiles),
            (None, b) => self.obstacles = b,
            _ => {}
        }
        match (self.places.as_mut(), places) {
            (Some(a), Some(b)) => {
                a.places.extend(b.places);
                Places::normalise(&mut a.places);
                a.landmarks.extend(b.landmarks);
                crate::landmarks::normalise(&mut a.landmarks);
            }
            (None, b) => self.places = b,
            _ => {}
        }
        match (self.junctions.take(), junctions) {
            (Some(a), Some(b)) => {
                let mut a = Arc::unwrap_or_clone(a);
                let b = Arc::unwrap_or_clone(b);
                a.index = match (a.index, b.index) {
                    (Some(x), Some(y)) => {
                        let mut x = Arc::unwrap_or_clone(x);
                        let y = Arc::unwrap_or_clone(y);
                        x.rules.append(y.rules);
                        x.rules.sort(false);
                        Some(Arc::new(x))
                    }
                    (x, y) => x.or(y),
                };
                a.strip_edges = match (a.strip_edges, b.strip_edges) {
                    (Some(mut x), Some(y)) => {
                        x.tiles.extend(y.tiles);
                        Some(x)
                    }
                    (x, y) => x.or(y),
                };
                a.mini_roundabouts = match (a.mini_roundabouts, b.mini_roundabouts) {
                    (Some(mut x), Some(y)) => {
                        x.vertices.extend(y.vertices);
                        x.vertices.sort_unstable();
                        Some(x)
                    }
                    (x, y) => x.or(y),
                };
                self.junctions = Some(Arc::new(a));
            }
            (a, b) => self.junctions = a.or(b),
        }
        match (self.traffic.take(), traffic) {
            (Some(a), Some(b)) => {
                let mut a = Arc::unwrap_or_clone(a);
                let b = Arc::unwrap_or_clone(b);
                a.edges.extend(b.edges);
                a.controls.extend(b.controls);
                a.sort();
                a.stops.extend(b.stops);
                a.bus_routes.extend(b.bus_routes);
                a.parking.extend(b.parking);
                a.blocks.absorb(b.blocks);
                self.traffic = Some(Arc::new(a));
            }
            (a, b) => self.traffic = a.or(b),
        }
        match (self.aero.as_mut(), aero) {
            (Some(a), Some(b)) => {
                a.aerodromes.extend(b.aerodromes);
                a.runways.extend(b.runways);
                a.helipads.extend(b.helipads);
            }
            (None, b) => self.aero = b,
            _ => {}
        }
        if self.projection.is_none() {
            self.projection = projection;
        }
    }
}

/// What [`StreamedPackage::drop_block_extras`] took out of a base.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExtrasDropped {
    pub places: usize,
    pub landmarks: usize,
    pub tunnels: usize,
    pub layers: usize,
}

/// Whether `p` lies in one of the boxes (lo inclusive, hi exclusive: a
/// point on a block line belongs to one block).
fn in_rects(p: [f32; 2], rects: &[([f64; 2], [f64; 2])]) -> bool {
    let p = [f64::from(p[0]), f64::from(p[1])];
    rects
        .iter()
        .any(|(lo, hi)| p[0] >= lo[0] && p[0] < hi[0] && p[1] >= lo[1] && p[1] < hi[1])
}

impl StreamedPackage {
    /// Takes the small parts of dropped graph blocks out of the base (spec
    /// 4.7.5 E2 part 2: what a lean ride holds of the blocks behind it):
    /// the places and landmarks that lie in a dropped block's box `gone`
    /// and in none of the boxes `held` of the blocks still loaded, and the
    /// tunnel sections and road layers of edge ids no live road of `graph`
    /// carries. Only what is found again by position or by edge id is
    /// taken – the parts that belong to one block alone; the rest (region,
    /// time zone, look, the junction rules) stays.
    pub fn drop_block_extras(
        &mut self,
        gone: &[([f64; 2], [f64; 2])],
        held: &[([f64; 2], [f64; 2])],
        graph: &RoadGraph,
    ) -> ExtrasDropped {
        let mut out = ExtrasDropped::default();
        let off = |p: [f32; 2]| in_rects(p, gone) && !in_rects(p, held);
        if let Some(pl) = self.base.places.as_mut() {
            let n = pl.places.len();
            pl.places.retain(|p| !off(p.pos));
            out.places = n - pl.places.len();
            let n = pl.landmarks.len();
            pl.landmarks.retain(|l| !off(l.pos));
            out.landmarks = n - pl.landmarks.len();
        }
        let live: std::collections::HashSet<u64> = graph
            .edges
            .iter()
            .filter(|e| !e.is_tombstone())
            .map(|e| e.id.0)
            .collect();
        if let Some(t) = self.base.look.tunnels.as_mut() {
            let n = t.edges.len();
            t.edges.retain(|id, _| live.contains(id));
            out.tunnels = n - t.edges.len();
        }
        if let Some(l) = self.base.look.road_layers.as_mut() {
            let n = l.edges.len();
            l.edges.retain(|id, _| live.contains(id));
            out.layers = n - l.edges.len();
        }
        if let Some(t) = self.base.traffic.as_mut()
            && !t.blocks.is_empty()
        {
            Arc::make_mut(t).blocks.drop_rects(gone);
        }
        out
    }

    /// Puts a block's small parts back when it is loaded again after a drop
    /// ([`Self::drop_block_extras`]): the places and landmarks of `other`
    /// (the block's package) in its box `rect` that the base does not hold,
    /// and its tunnel sections and road layers. Nothing else is absorbed a
    /// second time.
    pub fn restore_block_extras(&mut self, other: &StreamedPackage, rect: ([f64; 2], [f64; 2])) {
        let o = &other.base;
        if let Some(op) = o.places.as_ref() {
            let mine = self
                .base
                .places
                .get_or_insert_with(|| crate::places::Places::new(Vec::new()));
            let rects = [rect];
            let mut added = false;
            for p in op.places.iter().filter(|p| in_rects(p.pos, &rects)) {
                if !mine
                    .places
                    .iter()
                    .any(|q| q.osm_id == p.osm_id && q.name == p.name && q.pos == p.pos)
                {
                    mine.places.push(p.clone());
                    added = true;
                }
            }
            for l in op.landmarks.iter().filter(|l| in_rects(l.pos, &rects)) {
                if !mine
                    .landmarks
                    .iter()
                    .any(|q| q.osm_id == l.osm_id && q.name == l.name && q.pos == l.pos)
                {
                    mine.landmarks.push(l.clone());
                    added = true;
                }
            }
            if added {
                crate::places::Places::normalise(&mut mine.places);
                crate::landmarks::normalise(&mut mine.landmarks);
            }
        }
        if let Some(t) = o.look.tunnels.as_ref() {
            let mine = self.base.look.tunnels.get_or_insert_with(Default::default);
            for (id, s) in &t.edges {
                mine.edges.entry(*id).or_insert_with(|| s.clone());
            }
        }
        if let Some(l) = o.look.road_layers.as_ref() {
            let mine = self
                .base
                .look
                .road_layers
                .get_or_insert_with(Default::default);
            for (id, v) in &l.edges {
                mine.edges.entry(*id).or_insert(*v);
            }
        }
        if let Some(t) = o.traffic.as_ref().filter(|t| !t.blocks.is_empty()) {
            let mine = self
                .base
                .traffic
                .get_or_insert_with(|| crate::traffic::TrafficData::for_ride(t));
            Arc::make_mut(mine).blocks.absorb(t.blocks.clone());
        }
    }

    /// Adds another part of the same package (the grid's blocks joined
    /// into one base, spec 4.7.4 S-3a): [`WorldPackage::absorb`] and the
    /// per-tile road looks and land use.
    pub fn absorb(&mut self, other: StreamedPackage) -> Result<(), String> {
        let StreamedPackage {
            head: _,
            base,
            surfaces,
            dress,
            lit,
            condition,
            landuse,
            tile_details: _,
            edge_ids: _,
        } = other;
        self.base.absorb(base);
        self.surfaces.extend(surfaces);
        self.dress.extend(dress);
        self.lit.extend(lit);
        self.condition.extend(condition);
        match (self.landuse.as_mut(), landuse) {
            (Some(a), Some(b)) => a.absorb(b)?,
            (None, b) => self.landuse = b,
            _ => {}
        }
        Ok(())
    }

    /// The base's road graph replaced (the grid's joined blocks).
    pub fn set_graph(&mut self, graph: Option<Arc<RoadGraph>>) {
        self.base.graph = graph;
        self.edge_ids = None;
    }

    /// Takes a graph block's road network parts out of its package – the
    /// graph, the stored junction rules (returned) and the road traffic's
    /// rules (dropped here; an `OCWBLK03` block's come back as its own
    /// part, [`Self::set_block_traffic`]) – so the rest
    /// (places, tunnels, regions …) can be absorbed into a part's base
    /// (spec 4.7.4 *The browser's lean grid ride*,
    /// [`crate::grid::part::GraphPart`]).
    pub fn take_road_parts(&mut self) -> Option<Arc<crate::junction::section::JunctionData>> {
        self.base.graph = None;
        self.base.traffic = None;
        self.edge_ids = None;
        self.base.junctions.take()
    }

    /// The `TRFC` of the package (a graph block's, before
    /// [`Self::take_road_parts`]).
    pub fn traffic(&self) -> Option<&Arc<crate::traffic::TrafficData>> {
        self.base.traffic.as_ref()
    }

    /// Gives the package of keyed graph block `block` its road traffic
    /// data as the block's own part (spec 4.7.5 *Road traffic on a lean
    /// network*; [`crate::traffic::TrafficBlocks`]), beside whatever `TRFC`
    /// lists it still has.
    pub fn set_block_traffic(
        &mut self,
        block: crate::grid::GridBlock,
        part: crate::traffic::BlockTraffic,
    ) {
        let country = part.data.country;
        let t = self.base.traffic.get_or_insert_with(|| {
            Arc::new(crate::traffic::TrafficData {
                country,
                ..Default::default()
            })
        });
        Arc::make_mut(t)
            .blocks
            .absorb(crate::traffic::TrafficBlocks::one(block, part));
    }

    /// Drops the zone's joined `TRFC` lists where the base has them block
    /// by block (a game server that rides, never cuts the zone again).
    pub fn slim_traffic(&mut self) {
        if let Some(t) = self.base.traffic.as_mut() {
            *t = crate::traffic::TrafficData::for_ride(t);
        }
    }
    /// Takes a keyed graph block's graph and junction records out of its
    /// package (spec 4.7.5 E1: the game server's whole zone joined block by
    /// block like a part), keeping its traffic rules (by edge id).
    pub fn take_graph_parts(&mut self) -> Option<Arc<crate::junction::section::JunctionData>> {
        self.base.graph = None;
        self.edge_ids = None;
        self.base.junctions.take()
    }

    /// The base's graph replaced by a grid part's (`fingerprint`: its
    /// [`RoadGraph::fingerprint`]) with its remapped junction rules: the
    /// strip edges of the tiles already here are kept – a part grows by
    /// appending, so their edge indices stay right – and named for the
    /// new graph.
    pub fn set_part_graph(
        &mut self,
        graph: Arc<RoadGraph>,
        fingerprint: u64,
        junctions: Option<crate::junction::section::JunctionData>,
    ) {
        let strips = self
            .base
            .junctions
            .as_ref()
            .and_then(|j| j.strip_edges.clone())
            .map(|mut s| {
                s.fingerprint = fingerprint;
                s
            });
        let mut j = junctions.unwrap_or_default();
        j.strip_edges = strips;
        let empty = j.index.is_none()
            && j.strip_edges.is_none()
            && j.mini_roundabouts.is_none()
            && j.wire.is_none();
        self.base.junctions = (!empty).then(|| Arc::new(j));
        self.edge_ids = Some(Arc::new((
            fingerprint,
            graph
                .edges
                .iter()
                .enumerate()
                .map(|(i, e)| (e.id.0, i as u32))
                .collect(),
        )));
        self.base.graph = Some(graph);
    }

    /// Whether each tile chunk carries the tile's own details after its
    /// record (spec 4.7.4 Q11 (a): a grid zone whose blocks hold only the
    /// road network).
    pub fn carries_tile_details(&self) -> bool {
        self.tile_details
    }

    /// The tile chunks carry their tiles' details (the grid's thin
    /// blocks, [`crate::grid::assemble`]).
    pub fn set_tile_details(&mut self, on: bool) {
        self.tile_details = on;
    }

    /// A tile chunk taken apart: the tile record (decoded) and, when the
    /// chunks carry their details, the sections after it (a tile file's
    /// `SECT` part: a section count, then the sections).
    fn split_chunk<'a>(&self, bytes: &'a [u8]) -> Result<(Tile, Option<&'a [u8]>), String> {
        let mut r = Bytes::new(bytes);
        let tile = read_tile(&mut r, self.head.samples, true)?;
        if !self.tile_details {
            r.finish("tile")?;
            return Ok((tile, None));
        }
        let at = r.position();
        Ok((tile, Some(&bytes[at..])))
    }

    /// A tile's details (the sections part of its tile file) decoded as a
    /// package part without tiles, and its strip edges by stable id.
    fn tile_details_of(
        &self,
        sect: &[u8],
        skip: &[[u8; 4]],
    ) -> Result<(StreamedPackage, Option<Vec<u64>>), String> {
        let mut r = Bytes::new(sect);
        let s = read_sections(&mut r, self.head.samples, true, true, skip)?;
        r.finish("tile details")?;
        let ids = crate::grid::files::strip_edge_ids_in_sections(sect)?;
        Ok((Self::of_sections(self.head.clone(), s), ids))
    }

    /// The road looks (surfaces, dress, lights, condition) of `from`'s
    /// maps put on `tile`.
    fn apply_looks(from: &StreamedPackage, tile: &mut Tile) -> Result<(), String> {
        if let Some(s) = from.surfaces.get(&tile.key) {
            apply_surfaces(tile, s)?;
        }
        if let Some(d) = from.dress.get(&tile.key) {
            apply_dress(tile, d)?;
        }
        if let Some(l) = from.lit.get(&tile.key) {
            apply_lit(tile, l)?;
        }
        if let Some(c) = from.condition.get(&tile.key) {
            apply_condition(tile, c)?;
        }
        Ok(())
    }

    /// A tile chunk that arrived (spec 4.7.4 Q11 (a)): decoded like
    /// [`StreamedPackage::read_tile`], and when the chunks carry their
    /// tiles' details, those details – land use, buildings, bridges, roof
    /// colours, seasons, forest, vegetation, water lines, obstacles, road
    /// looks and strip edges – are added to the base, so
    /// [`StreamedPackage::package`] has them for this tile from now on
    /// (until [`StreamedPackage::drop_tile_details`]).
    pub fn arrive_tile(&mut self, bytes: &[u8]) -> Result<Tile, String> {
        let (mut tile, rest) = self.split_chunk(bytes)?;
        if let Some(sect) = rest {
            let (d, ids) = self.tile_details_of(sect, &[])?;
            self.add_tile_details(tile.key, d, ids)?;
        }
        Self::apply_looks(self, &mut tile)?;
        Ok(tile)
    }

    /// Adds one tile's decoded details (replacing what it had).
    fn add_tile_details(
        &mut self,
        key: TileKey,
        d: StreamedPackage,
        ids: Option<Vec<u64>>,
    ) -> Result<(), String> {
        if self.landuse.as_ref().is_some_and(|l| l.has(key))
            || self.base.look.water_detail.contains_key(&key)
        {
            self.drop_tile_details(key);
        }
        self.absorb(d)?;
        let Some(ids) = ids else {
            return Ok(());
        };
        let Some(g) = self.base.graph.clone() else {
            return Ok(());
        };
        let lookup = self
            .edge_ids
            .get_or_insert_with(|| {
                Arc::new((
                    g.fingerprint(),
                    g.edges
                        .iter()
                        .enumerate()
                        .map(|(i, e)| (e.id.0, i as u32))
                        .collect(),
                ))
            })
            .clone();
        let idx: Vec<u32> = ids
            .iter()
            .map(|id| {
                lookup
                    .1
                    .get(id)
                    .copied()
                    .unwrap_or(crate::junction::section::NO_EDGE)
            })
            .collect();
        let j =
            Arc::make_mut(self.base.junctions.get_or_insert_with(|| {
                Arc::new(crate::junction::section::JunctionData::default())
            }));
        let s = j
            .strip_edges
            .get_or_insert_with(|| crate::junction::section::StripEdges {
                fingerprint: lookup.0,
                tiles: BTreeMap::new(),
            });
        s.fingerprint = lookup.0;
        s.tiles.insert(key, idx);
        Ok(())
    }

    /// Forgets tile `key`'s details (its tile left the memory; spec 4.7.4
    /// Q11 (a)). Only for chunks that carry their details – a package's
    /// base keeps its own. The sea tile's land use stays (the far
    /// terrain's sea).
    pub fn drop_tile_details(&mut self, key: TileKey) {
        if !self.tile_details {
            return;
        }
        self.base.remove_tile_parts(key);
        self.surfaces.remove(&key);
        self.dress.remove(&key);
        self.lit.remove(&key);
        self.condition.remove(&key);
        if let Some(l) = self.landuse.as_mut()
            && l.has(key)
            && l.sea_tile != Some(key)
        {
            let keep: BTreeSet<TileKey> = l.keys().filter(|k| *k != key).collect();
            l.retain(&keep);
        }
    }

    /// Adds what the far meshes read of a tile chunk's details – the land
    /// use, seasonal maps, forest and vegetation
    /// ([`StreamedPackage::far_package`]) – and nothing else: the far
    /// level of a grid zone whose chunks carry their details (spec 4.7.4
    /// Q11 (a)). A chunk without details adds nothing.
    pub fn add_far_details(&mut self, bytes: &[u8]) -> Result<(), String> {
        let (_, rest) = self.split_chunk(bytes)?;
        let Some(sect) = rest else {
            return Ok(());
        };
        // The far mesh uses only the regular grid. Avoid inflating or
        // allocating the near bank geometry merely to discard it.
        let (mut d, _) = self.tile_details_of(sect, &[*crate::water_detail::TAG])?;
        let b = &mut d.base;
        let keep = crate::look::RegionLook {
            seasons: b.look.seasons.take(),
            forest: b.look.forest.take(),
            vegetation: b.look.vegetation.take(),
            ..Default::default()
        };
        let far = StreamedPackage {
            head: d.head.clone(),
            base: WorldPackage {
                look: keep,
                projection: b.projection,
                ..WorldPackage::empty_like(b)
            },
            surfaces: BTreeMap::new(),
            dress: BTreeMap::new(),
            lit: BTreeMap::new(),
            condition: BTreeMap::new(),
            landuse: d.landuse.take(),
            tile_details: false,
            edge_ids: None,
        };
        self.absorb(far)
    }

    /// The base's routes in a new order (the grid's blocks keep each
    /// route's place in the package).
    pub fn routes_mut(&mut self) -> &mut Vec<GraphRoute> {
        &mut self.base.routes
    }

    /// The header replaced (the grid's joined blocks: the tile count).
    pub fn set_head(&mut self, head: PackageHead) {
        self.head = head;
    }
}

/// Tags and payload sizes of the tagged sections of an encoded package
/// (empty for version 1 or unreadable bytes), for reports.
pub fn section_sizes(bytes: &[u8]) -> Vec<([u8; 4], u64)> {
    section_spans(bytes)
        .map(|(_, s)| s.into_iter().map(|(t, r)| (t, r.len() as u64)).collect())
        .unwrap_or_default()
}

/// Where the sections of an encoded package start (the offset of the
/// section count) and each section's tag and payload range; `Ok((len,
/// []))` for version 1.
/// A section's tag and payload range in the encoded package.
type SectionSpan = ([u8; 4], std::ops::Range<usize>);

fn section_spans(bytes: &[u8]) -> Result<(usize, Vec<SectionSpan>), String> {
    let mut r = Bytes::new(bytes);
    if r.take(8)? != MAGIC_V2 {
        return Ok((bytes.len(), Vec::new()));
    }
    let name_len = r.u32()? as usize;
    r.take(name_len + 16 + 4)?;
    let samples = r.u32()? as usize;
    for _ in 0..r.u32()? {
        r.take(8 + samples * samples * 4)?;
        for _ in 0..r.u32()? {
            r.take(5)?;
            let pts = r.u32()? as usize;
            r.take(pts * 12)?;
        }
    }
    let start = r.pos;
    let mut out = Vec::new();
    for _ in 0..r.u32()? {
        let tag: [u8; 4] = r.arr()?;
        let len = usize::try_from(r.u64()?).map_err(|_| "section too large")?;
        let at = r.pos;
        r.take(len)?;
        out.push((tag, at..at + len));
    }
    if r.pos != bytes.len() {
        return Err("trailing bytes after the last section".into());
    }
    Ok((start, out))
}

/// Where the header, the tile records and the sections (the count and
/// the tagged sections; empty for version 1) of an encoded package lie
/// (the grid's tile and block files take them apart, spec 4.7.4 S-3a).
#[allow(clippy::type_complexity)]
pub fn package_layout(
    bytes: &[u8],
) -> Result<
    (
        std::ops::Range<usize>,
        std::ops::Range<usize>,
        std::ops::Range<usize>,
    ),
    String,
> {
    let mut r = Bytes::new(bytes);
    read_head(&mut r)?;
    let header = 0..r.pos;
    let (start, _) = section_spans(bytes)?;
    if bytes[..8] == *MAGIC {
        return Ok((
            header.clone(),
            header.end..bytes.len(),
            bytes.len()..bytes.len(),
        ));
    }
    Ok((header.clone(), header.end..start, start..bytes.len()))
}

/// Each section's tag and payload range.
pub type SectionSpans = Vec<([u8; 4], std::ops::Range<usize>)>;

/// Each section's tag and payload range in an encoded package (none for
/// version 1).
pub fn section_list(bytes: &[u8]) -> Result<SectionSpans, String> {
    section_spans(bytes).map(|(_, s)| s)
}

/// A tile's record as the package holds it (its `tile X,Z` chunk): key,
/// heights, road strips.
fn write_tile_record(t: &Tile, b: &mut Vec<u8>) {
    b.extend(t.key.x.to_le_bytes());
    b.extend(t.key.z.to_le_bytes());
    for h in &t.heights {
        b.extend(h.to_le_bytes());
    }
    b.extend((t.roads.len() as u32).to_le_bytes());
    for r in &t.roads {
        b.push(class_code(r.class));
        b.extend(r.width_m.to_le_bytes());
        b.extend((r.points.len() as u32).to_le_bytes());
        for p in &r.points {
            for c in p {
                b.extend(c.to_le_bytes());
            }
        }
    }
}

/// [`write_tile_record`] into a new buffer: the bytes of the tile's chunk.
pub fn tile_record(t: &Tile) -> Vec<u8> {
    let mut b = Vec::new();
    write_tile_record(t, &mut b);
    b
}

/// The encoded package with one section's payload replaced (or the
/// section appended when it has none), every other byte as it was: a
/// later build step that changes only its own section (spec 18E T11:
/// `world-builder traffic-counts` rewrites `TRFC`). Version 1 packages
/// have no sections and are refused.
pub fn replace_section(bytes: &[u8], tag: &[u8; 4], payload: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() < 8 || &bytes[..8] != MAGIC_V2 {
        return Err("not an OCWPKG02 package (no sections)".into());
    }
    let (start, spans) = section_spans(bytes)?;
    let mut out = Vec::with_capacity(bytes.len() + payload.len());
    let found = spans.iter().position(|(t, _)| t == tag);
    match found {
        Some(i) => {
            let range = spans[i].1.clone();
            // The length field sits right before the payload.
            out.extend_from_slice(&bytes[..range.start - 8]);
            out.extend((payload.len() as u64).to_le_bytes());
            out.extend_from_slice(payload);
            out.extend_from_slice(&bytes[range.end..]);
        }
        None => {
            out.extend_from_slice(&bytes[..start]);
            out.extend((spans.len() as u32 + 1).to_le_bytes());
            out.extend_from_slice(&bytes[start + 4..]);
            out.extend_from_slice(tag);
            out.extend((payload.len() as u64).to_le_bytes());
            out.extend_from_slice(payload);
        }
    }
    Ok(out)
}

/// Layout version inside the routes section.
const ROUTES_VERSION: u32 = 1;

/// Writes the routes section payload (spec §2.7: routes reference stable
/// edge IDs, so they survive rebuilds):
///
/// ```text
/// layout version: u32 (1)
/// route count: u32, then per route:
///   name: u16 length + UTF-8   flags: u8 (1 loop, 2 off-road rule)
///   [off-road rule (flag 2, only when not 80 m / 30 m; 2.7 Q3): min, away f64]
///   step count: u32
///   per step: kind u8 (0 edge, 1 U-turn, 2 off-road part); edges: stable
///   id u64, from, to: f64; off-road parts (spec 2.2.1, M7; older readers
///   refuse the section): anchors u8 (1 from, 2 to, 4 trees follow), each
///   anchor stable id u64 + metres f64, point count u32, per point x, z, y
///   f64 (y NaN: not known), surface u8 (index in `Surface::ALL`, 255: not
///   known); with bit 4 a tree count u32, per tree x, z, radius f64 (2.7 Q2)
/// ```
pub fn write_routes(routes: &[GraphRoute], b: &mut Vec<u8>) {
    b.extend(ROUTES_VERSION.to_le_bytes());
    b.extend((routes.len() as u32).to_le_bytes());
    for r in routes {
        let mut end = r.name.len().min(usize::from(u16::MAX));
        while !r.name.is_char_boundary(end) {
            end -= 1;
        }
        b.extend((end as u16).to_le_bytes());
        b.extend(&r.name.as_bytes()[..end]);
        let rule = !r.off_road.is_default();
        b.push(u8::from(r.is_loop) | (u8::from(rule) << 1));
        if rule {
            b.extend(r.off_road.min_m.to_le_bytes());
            b.extend(r.off_road.away_m.to_le_bytes());
        }
        b.extend((r.steps.len() as u32).to_le_bytes());
        for s in &r.steps {
            match *s {
                RouteStep::Edge { id, from_m, to_m } => {
                    b.push(0);
                    b.extend(id.0.to_le_bytes());
                    b.extend(from_m.to_le_bytes());
                    b.extend(to_m.to_le_bytes());
                }
                RouteStep::Turnaround => b.push(1),
                RouteStep::Track(ref t) => {
                    b.push(2);
                    b.push(
                        u8::from(t.from_edge.is_some())
                            | (u8::from(t.to_edge.is_some()) << 1)
                            | (u8::from(!t.trunks.is_empty()) << 2),
                    );
                    for (id, m) in [t.from_edge, t.to_edge].into_iter().flatten() {
                        b.extend(id.0.to_le_bytes());
                        b.extend(m.to_le_bytes());
                    }
                    b.extend((t.points.len() as u32).to_le_bytes());
                    for p in &t.points {
                        b.extend(p.x.to_le_bytes());
                        b.extend(p.z.to_le_bytes());
                        b.extend(p.y.unwrap_or(f64::NAN).to_le_bytes());
                        b.push(p.surface.map_or(255, |f| {
                            crate::surface::Surface::ALL
                                .iter()
                                .position(|&s| s == f)
                                .unwrap_or(0) as u8
                        }));
                    }
                    if !t.trunks.is_empty() {
                        b.extend((t.trunks.len() as u32).to_le_bytes());
                        for k in &t.trunks {
                            b.extend(k.x.to_le_bytes());
                            b.extend(k.z.to_le_bytes());
                            b.extend(k.r.to_le_bytes());
                        }
                    }
                }
            }
        }
    }
}

/// Reads a routes section payload written by [`write_routes`].
pub fn read_routes(bytes: &[u8]) -> Result<Vec<GraphRoute>, String> {
    let mut r = Bytes { b: bytes, pos: 0 };
    let version = r.u32()?;
    if version != ROUTES_VERSION {
        return Err(format!("routes layout {version} is not supported"));
    }
    let n = r.u32()?;
    let mut out = Vec::new();
    for _ in 0..n {
        let len = u16::from_le_bytes(r.arr()?) as usize;
        let name = String::from_utf8(r.take(len)?.to_vec()).map_err(|e| e.to_string())?;
        let flags = r.u8()?;
        let is_loop = flags & 1 != 0;
        let off_road = if flags & 2 != 0 {
            crate::graph_route::OffRoadRule::new(r.f64()?, r.f64()?)
        } else {
            crate::graph_route::OffRoadRule::default()
        };
        let count = r.u32()?;
        let mut steps = Vec::new();
        for _ in 0..count {
            steps.push(match r.u8()? {
                0 => RouteStep::Edge {
                    id: EdgeId(r.u64()?),
                    from_m: r.f64()?,
                    to_m: r.f64()?,
                },
                1 => RouteStep::Turnaround,
                2 => {
                    let anchors = r.u8()?;
                    let mut anchor = |bit: u8| -> Result<Option<(EdgeId, f64)>, String> {
                        Ok(if anchors & bit != 0 {
                            Some((EdgeId(r.u64()?), r.f64()?))
                        } else {
                            None
                        })
                    };
                    let from_edge = anchor(1)?;
                    let to_edge = anchor(2)?;
                    let n = r.u32()?;
                    let mut points = Vec::new();
                    for _ in 0..n {
                        let (x, z, y) = (r.f64()?, r.f64()?, r.f64()?);
                        let surface = crate::surface::Surface::ALL
                            .get(usize::from(r.u8()?))
                            .copied();
                        points.push(crate::graph_route::TrackPoint {
                            x,
                            z,
                            y: (!y.is_nan()).then_some(y),
                            surface,
                        });
                    }
                    let mut trunks = Vec::new();
                    if anchors & 4 != 0 {
                        for _ in 0..r.u32()? {
                            let (x, z, rad) = (r.f64()?, r.f64()?, r.f64()?);
                            trunks.push(crate::graph_route::StoredTrunk { x, z, r: rad });
                        }
                    }
                    RouteStep::Track(crate::graph_route::TrackStep {
                        points,
                        from_edge,
                        to_edge,
                        trunks,
                    })
                }
                k => return Err(format!("unknown route step kind {k}")),
            });
        }
        out.push(GraphRoute {
            name,
            steps,
            is_loop,
            off_road,
        });
    }
    if r.pos != bytes.len() {
        return Err("trailing bytes in the routes section".into());
    }
    Ok(out)
}

const FLAG_BRIDGE: u8 = 1;
const FLAG_TUNNEL: u8 = 2;
const FLAG_BOUNDARY: u8 = 4;
const FLAG_DEAD_END: u8 = 8;
const FLAG_NAME: u8 = 16;
/// Closed for bikes, "no bicycles" (spec 2.2.1; added 2026-12-17 – older
/// readers ignore the bit and ride it as open).
const FLAG_NO_BIKES: u8 = 32;
/// Closed for bikes, "dismount".
const FLAG_DISMOUNT: u8 = 64;

/// Writes the graph section payload:
///
/// ```text
/// layout version: u32 (1)
/// vertex count: u32, vertices: [f64; 2] (x, z)
/// boundary vertex count: u32, vertex indices: u32
/// edge count: u32, then per edge:
///   stable id: u64   from, to: u32 u32   class: u8
///   oneway: u8 (0 no, 1 forward, 2 backward)
///   flags: u8 (1 bridge, 2 tunnel, 4 boundary, 8 dead end, 16 name,
///              32 no bicycles, 64 dismount)
///   width: f32   [dead-end distance: f64]   OSM way: i64
///   [name: u16 length + UTF-8]
///   point count: u32, points: [f64; 2]   profile count: u32, heights: f32
/// ```
pub fn write_graph(g: &RoadGraph, b: &mut Vec<u8>) {
    write_graph_with(g, b, usize::MAX, &mut |_| {});
}

/// [`write_graph`] handing `b` to `flush` whenever it holds `every` bytes
/// or more (and once at the end), which may empty it: the graph's
/// fingerprint hashes the bytes without holding all of them
/// ([`RoadGraph::fingerprint`]; Tenerife's graph is 20 MB written, and a
/// browser makes the fingerprint while a world loads, 14 Phase 10, 10G).
pub fn write_graph_with(
    g: &RoadGraph,
    b: &mut Vec<u8>,
    every: usize,
    flush: &mut dyn FnMut(&mut Vec<u8>),
) {
    let mut full = |b: &mut Vec<u8>| {
        if b.len() >= every {
            flush(b);
        }
    };
    b.extend(GRAPH_VERSION.to_le_bytes());
    b.extend((g.vertices.len() as u32).to_le_bytes());
    for v in &g.vertices {
        b.extend(v[0].to_le_bytes());
        b.extend(v[1].to_le_bytes());
        full(b);
    }
    b.extend((g.boundary_vertices.len() as u32).to_le_bytes());
    for v in &g.boundary_vertices {
        b.extend(v.0.to_le_bytes());
    }
    b.extend((g.edges.len() as u32).to_le_bytes());
    for e in &g.edges {
        b.extend(e.id.0.to_le_bytes());
        b.extend(e.from.0.to_le_bytes());
        b.extend(e.to.0.to_le_bytes());
        b.push(class_code(e.class));
        b.push(match e.oneway {
            Oneway::No => 0,
            Oneway::Forward => 1,
            Oneway::Backward => 2,
        });
        // Names are short; a pathological one is cut at a char boundary.
        let name = e.name.as_deref().map(|n| {
            let mut end = n.len().min(usize::from(u16::MAX));
            while !n.is_char_boundary(end) {
                end -= 1;
            }
            &n.as_bytes()[..end]
        });
        let mut flags = 0;
        for (on, flag) in [
            (e.bridge, FLAG_BRIDGE),
            (e.tunnel, FLAG_TUNNEL),
            (e.boundary, FLAG_BOUNDARY),
            (e.dead_end_m.is_some(), FLAG_DEAD_END),
            (name.is_some(), FLAG_NAME),
            (e.bike == BikeAccess::NoBicycles, FLAG_NO_BIKES),
            (e.bike == BikeAccess::Dismount, FLAG_DISMOUNT),
        ] {
            if on {
                flags |= flag;
            }
        }
        b.push(flags);
        b.extend((e.width_m as f32).to_le_bytes());
        if let Some(d) = e.dead_end_m {
            b.extend(d.to_le_bytes());
        }
        b.extend(e.osm_way.to_le_bytes());
        if let Some(n) = name {
            b.extend((n.len() as u16).to_le_bytes());
            b.extend(n);
        }
        b.extend((e.points.len() as u32).to_le_bytes());
        for p in &e.points {
            b.extend(p[0].to_le_bytes());
            b.extend(p[1].to_le_bytes());
        }
        b.extend((e.profile.len() as u32).to_le_bytes());
        for h in &e.profile {
            b.extend((*h as f32).to_le_bytes());
        }
        full(b);
    }
    if every != usize::MAX {
        flush(b);
    }
}

/// Reads a graph section payload written by [`write_graph`].
pub fn read_graph(bytes: &[u8]) -> Result<RoadGraph, String> {
    let mut r = Bytes { b: bytes, pos: 0 };
    let version = r.u32()?;
    if version != GRAPH_VERSION {
        return Err(format!("road graph layout {version} is not supported"));
    }
    let n = r.u32()? as usize;
    let vertices = (0..n)
        .map(|_| Ok([r.f64()?, r.f64()?]))
        .collect::<Result<Vec<_>, String>>()?;
    let mut boundary_vertices = std::collections::BTreeSet::new();
    for _ in 0..r.u32()? {
        let v = r.u32()?;
        if v as usize >= n {
            return Err(format!("boundary vertex {v} out of range"));
        }
        boundary_vertices.insert(VertexId(v));
    }
    let ne = r.u32()?;
    let mut edges = Vec::with_capacity(ne.min(1 << 20) as usize);
    for _ in 0..ne {
        let id = EdgeId(r.u64()?);
        let (from, to) = (r.u32()?, r.u32()?);
        if from as usize >= n || to as usize >= n {
            return Err(format!("edge {} has a vertex out of range", id.0));
        }
        let class = class_from(r.u8()?)?;
        let oneway = match r.u8()? {
            0 => Oneway::No,
            1 => Oneway::Forward,
            2 => Oneway::Backward,
            x => return Err(format!("unknown oneway code {x}")),
        };
        let flags = r.u8()?;
        let width_m = f64::from(r.f32()?);
        let dead_end_m = if flags & FLAG_DEAD_END != 0 {
            Some(r.f64()?)
        } else {
            None
        };
        let osm_way = r.i64()?;
        let name = if flags & FLAG_NAME != 0 {
            let len = usize::from(u16::from_le_bytes(r.arr()?));
            Some(String::from_utf8(r.take(len)?.to_vec()).map_err(|e| e.to_string())?)
        } else {
            None
        };
        let np = r.u32()?;
        let points = (0..np)
            .map(|_| Ok([r.f64()?, r.f64()?]))
            .collect::<Result<Vec<_>, String>>()?;
        if points.len() < 2 {
            return Err(format!("edge {} has fewer than two points", id.0));
        }
        let nh = r.u32()?;
        let profile = (0..nh)
            .map(|_| r.f32().map(f64::from))
            .collect::<Result<Vec<_>, String>>()?;
        edges.push(Edge {
            id,
            from: VertexId(from),
            to: VertexId(to),
            points,
            class,
            name,
            width_m,
            bridge: flags & FLAG_BRIDGE != 0,
            tunnel: flags & FLAG_TUNNEL != 0,
            dead_end_m,
            boundary: flags & FLAG_BOUNDARY != 0,
            oneway,
            bike: if flags & FLAG_NO_BIKES != 0 {
                BikeAccess::NoBicycles
            } else if flags & FLAG_DISMOUNT != 0 {
                BikeAccess::Dismount
            } else {
                BikeAccess::Open
            },
            osm_way,
            profile,
        });
    }
    if r.pos != bytes.len() {
        return Err("trailing bytes in the road graph section".into());
    }
    Ok(RoadGraph {
        vertices,
        edges,
        boundary_vertices,
    })
}

/// Every road class, in the order of their codes in the package.
pub const ROAD_CLASSES: [RoadClass; 10] = [
    RoadClass::Trunk,
    RoadClass::Primary,
    RoadClass::Secondary,
    RoadClass::Tertiary,
    RoadClass::Unclassified,
    RoadClass::Residential,
    RoadClass::Service,
    RoadClass::Track,
    RoadClass::Cycleway,
    RoadClass::Path,
];

fn class_code(c: RoadClass) -> u8 {
    ROAD_CLASSES
        .iter()
        .position(|&x| x == c)
        .expect("all classes listed") as u8
}

fn class_from(code: u8) -> Result<RoadClass, String> {
    ROAD_CLASSES
        .get(usize::from(code))
        .copied()
        .ok_or_else(|| format!("unknown road class {code}"))
}

pub(crate) struct Bytes<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Bytes<'a> {
    pub(crate) fn new(b: &'a [u8]) -> Self {
        Self { b, pos: 0 }
    }
    /// Bytes read so far.
    pub(crate) fn position(&self) -> usize {
        self.pos
    }

    /// Fails unless everything was read.
    pub(crate) fn finish(&self, what: &str) -> Result<(), String> {
        if self.pos == self.b.len() {
            Ok(())
        } else {
            Err(format!("trailing bytes in the {what}"))
        }
    }
    pub(crate) fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let s = self
            .b
            .get(self.pos..self.pos + n)
            .ok_or("package truncated")?;
        self.pos += n;
        Ok(s)
    }
    pub(crate) fn arr<const N: usize>(&mut self) -> Result<[u8; N], String> {
        Ok(self.take(N)?.try_into().expect("length N"))
    }
    pub(crate) fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    pub(crate) fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.arr()?))
    }
    pub(crate) fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_le_bytes(self.arr()?))
    }
    pub(crate) fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_le_bytes(self.arr()?))
    }
    pub(crate) fn f64(&mut self) -> Result<f64, String> {
        Ok(f64::from_le_bytes(self.arr()?))
    }
    pub(crate) fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.arr()?))
    }
    pub(crate) fn i64(&mut self) -> Result<i64, String> {
        Ok(i64::from_le_bytes(self.arr()?))
    }
}

/// The sidewalks of a package's resident tiles as the client draws them
/// (spec §14 Phase 8 T5), bucketed for lookups: riders beside the road
/// (wild mode) roll on them – up the kerb, not through it.
#[derive(Debug, Clone, Default)]
pub struct PavementIndex {
    /// Half widths and dresses of the strips with a sidewalk.
    strips: Vec<(f64, RoadDress)>,
    cells: std::collections::HashMap<(i64, i64), Vec<PaveSeg>>,
}

#[derive(Debug, Clone, Copy)]
struct PaveSeg {
    a: [f64; 3],
    b: [f64; 3],
    /// Arc length (3D, along the drawn points) at `a`, the segment's length.
    local: f64,
    len: f64,
    strip: u32,
}

/// Bucket size of [`PavementIndex`] (m).
const PAVE_CELL_M: f64 = 8.0;

impl PavementIndex {
    /// The sidewalks of every tile of `pkg` (its local metres).
    pub fn new(pkg: &WorldPackage) -> Self {
        Self::from_strips(pkg.tiles.values().flat_map(|t| &t.roads))
    }

    /// The sidewalks of `strips`.
    pub fn from_strips<'a>(strips: impl IntoIterator<Item = &'a RoadStrip>) -> Self {
        let mut ix = Self::default();
        {
            for r in strips {
                let reach = r.dress.sidewalks().into_iter().fold(0.0f32, f32::max);
                if reach <= 0.0 {
                    continue;
                }
                let strip = ix.strips.len() as u32;
                let half = f64::from(r.width_m) / 2.0;
                ix.strips.push((half, r.dress.clone()));
                let pad = half + f64::from(reach);
                let mut local = 0.0;
                for w in r.points.windows(2) {
                    let (a, b) = (w[0].map(f64::from), w[1].map(f64::from));
                    let len =
                        ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2))
                            .sqrt();
                    let seg = PaveSeg {
                        a,
                        b,
                        local,
                        len,
                        strip,
                    };
                    let k = |v: f64| (v / PAVE_CELL_M).floor() as i64;
                    for cx in k(a[0].min(b[0]) - pad)..=k(a[0].max(b[0]) + pad) {
                        for cz in k(a[2].min(b[2]) - pad)..=k(a[2].max(b[2]) + pad) {
                            ix.cells.entry((cx, cz)).or_default().push(seg);
                        }
                    }
                    local += len;
                }
            }
        }
        ix
    }

    pub fn is_empty(&self) -> bool {
        self.strips.is_empty()
    }

    /// Height of the sidewalk surface at local (x, z): beside a strip with
    /// a sidewalk on that side, from the kerb to its outer edge, the road
    /// surface ([`ROAD_LIFT_M`] above the centre line) plus the kerb,
    /// rising by [`crate::road_dress::SIDEWALK_FALL`] outwards (as
    /// `ocw-render::road_mesh` draws it), tapering into junction zones like
    /// the kerb; `None` off every sidewalk.
    pub fn height(&self, x: f64, z: f64) -> Option<f64> {
        let key = (
            (x / PAVE_CELL_M).floor() as i64,
            (z / PAVE_CELL_M).floor() as i64,
        );
        let mut best: Option<f64> = None;
        for s in self.cells.get(&key)? {
            let (a, b) = (s.a, s.b);
            let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
            let len2 = dx * dx + dz * dz;
            if len2 < 1e-12 {
                continue;
            }
            let t = ((x - a[0]) * dx + (z - a[2]) * dz) / len2;
            if !(0.0..=1.0).contains(&t) {
                continue;
            }
            let (half, dress) = &self.strips[s.strip as usize];
            // Right of the direction (dx, dz) is (-dz, dx).
            let across = ((x - a[0]) * -dz + (z - a[2]) * dx) / len2.sqrt();
            let side = usize::from(across > 0.0);
            let (sw, kerb) = dress.kerb_at(side, (s.local + s.len * t) as f32);
            let out = across.abs() - half;
            if sw > 0.0 && (0.0..=f64::from(sw)).contains(&out) {
                let y = a[1]
                    + (b[1] - a[1]) * t
                    + ROAD_LIFT_M
                    + f64::from(kerb)
                    + out * f64::from(crate::road_dress::SIDEWALK_FALL);
                best = Some(best.map_or(y, |h: f64| h.max(y)));
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn height_range_spans_all_tiles() {
        // Heights 10·i + k + 100·x over the tiles x = -1, 0, 1.
        assert_eq!(package().height_range(), Some((-100.0, 122.0)));
        let mut empty = package();
        empty.tiles.clear();
        assert_eq!(empty.height_range(), None);
    }

    fn package() -> WorldPackage {
        let mut tiles = BTreeMap::new();
        for (x, z) in [(0, 0), (1, 0), (-1, 2)] {
            let key = TileKey { x, z };
            tiles.insert(
                key,
                Tile {
                    key,
                    // 3 × 3 grid: height = 10·x_index + z_index + 100·tile x
                    heights: (0..9)
                        .map(|i| (i % 3 * 10 + i / 3 + 100 * x) as f32)
                        .collect(),
                    roads: vec![RoadStrip {
                        class: RoadClass::Secondary,
                        width_m: 6.5,
                        points: vec![[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]],
                        surface: RoadSurface::Asphalt,
                        dress: RoadDress::of_class(RoadClass::Secondary, 6.5),
                        lit: crate::RoadLit::Unknown,
                        condition: Default::default(),
                    }],
                },
            );
        }
        WorldPackage {
            name: "Test".into(),
            origin: (47.15, 9.55),
            tile_size_m: 1000.0,
            samples: 3,
            tiles,
            graph: None,
            landuse: None,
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

    /// A package of two 1 km tiles side by side (x = 0, 1) on a grid of
    /// `samples` per side, its heights the plane 0.1 x + 0.3 z + 7 m
    /// (exact in f32 at these magnitudes).
    fn plane_package(samples: u32) -> WorldPackage {
        let mut p = package();
        p.samples = samples;
        p.tiles.clear();
        let n = samples as usize;
        let s = 1000.0 / (samples - 1) as f32;
        for x in [0, 1] {
            let key = TileKey { x, z: 0 };
            let heights = (0..n * n)
                .map(|j| {
                    let (i, k) = ((j % n) as f32, (j / n) as f32);
                    0.1 * (x as f32 * 1000.0 + i * s) + 0.3 * k * s + 7.0
                })
                .collect();
            p.tiles.insert(
                key,
                Tile {
                    key,
                    heights,
                    roads: Vec::new(),
                },
            );
        }
        p
    }

    /// The 5 m ground grid (spec 4.3 *Resolution decision*, 2026-12-18) and
    /// the former 10 m one read alike: the spacing comes from the
    /// package's samples, heights are bilinear (exact on a plane), the
    /// two tiles meet without a step, the far terrain keeps every 100 m
    /// (every 20th sample of the 5 m grid, every 10th of the 10 m grid)
    /// and both survive the binary round trip.
    #[test]
    fn the_5_m_grid_and_the_10_m_grid_read_alike() {
        let plane = |x: f64, z: f64| 0.1 * x + 0.3 * z + 7.0;
        for (samples, spacing, stride) in [(201, 5.0, 20), (101, 10.0, 10)] {
            let p = plane_package(samples);
            assert_eq!(p.spacing_m(), spacing);
            for (x, z) in [
                (2.5, 2.5),
                (333.3, 777.7),
                (999.9, 10.0),
                (1000.0, 512.5),
                (1997.5, 3.0),
            ] {
                for h in [p.height(x, z).unwrap(), p.surface_height(x, z).unwrap()] {
                    assert!((h - plane(x, z)).abs() < 2e-3, "{samples}: {x},{z} {h}");
                }
            }
            // The seam at x = 1000: the border column is the same on both.
            let n = samples as usize;
            let (a, b) = (
                &p.tiles[&TileKey { x: 0, z: 0 }],
                &p.tiles[&TileKey { x: 1, z: 0 }],
            );
            for k in 0..n {
                assert!((a.heights[k * n + n - 1] - b.heights[k * n]).abs() < 1e-3);
            }
            let (st, m) = coarse_stride(samples, spacing, 100.0);
            assert_eq!((st, m), (stride, 11));
            let c = coarse_tile(a, samples, st);
            assert_eq!(c.heights.len(), 11 * 11);
            assert!((c.heights[3 * 11 + 4] - plane(400.0, 300.0) as f32).abs() < 1e-3);
            assert_eq!(WorldPackage::from_bytes(&p.to_bytes()).unwrap(), p);
        }
        // Four times the heights per tile: 201² instead of 101².
        assert_eq!(
            plane_package(201).tiles[&TileKey { x: 0, z: 0 }]
                .heights
                .len(),
            40_401
        );
    }

    /// Road heights under a point: on the strip (interpolated), not beside
    /// it; along a direction only strips running that way.
    #[test]
    fn road_heights_under_a_point_and_along_a_direction() {
        let p = package();
        // The strip runs from (1, 2, 3) to (4, 5, 6): diagonal in x/z.
        let h = p.road_heights(2.5, 4.5);
        assert_eq!(h.len(), 1, "{h:?}");
        assert!((h[0] - 3.5).abs() < 1e-6, "{h:?}");
        assert!(p.road_heights(20.0, 40.0).is_empty());
        let s = std::f64::consts::FRAC_1_SQRT_2;
        assert_eq!(p.road_heights_along(2.5, 4.5, Some([s, s])).len(), 1);
        assert_eq!(p.road_heights_along(2.5, 4.5, Some([-s, -s])).len(), 1);
        // A road crossing at right angles is another road.
        assert!(p.road_heights_along(2.5, 4.5, Some([s, -s])).is_empty());
    }

    /// Regression (spec §14 Phase 8 T5, wild mode): riders beside the road
    /// went through the kerbs; the sidewalk's drawn height is known – on
    /// the sidewalk only, raised by the kerb, tapering into junctions.
    #[test]
    #[ignore = "kerbs off until W2d (spec 4.8.10)"]
    fn the_sidewalk_height_is_the_kerb_above_the_road() {
        let mut p = package();
        let tile = p.tiles.get_mut(&TileKey { x: 0, z: 0 }).unwrap();
        let mut dress = RoadDress::of_class(RoadClass::Residential, 6.0);
        // A 2 m sidewalk on the left only (heading +x: left is −z).
        dress.sidewalk_m = [2.0, 0.0];
        dress.kerb_m = 0.12;
        tile.roads = vec![RoadStrip {
            class: RoadClass::Residential,
            width_m: 6.0,
            points: vec![[100.0, 10.0, 500.0], [200.0, 10.0, 500.0]],
            surface: RoadSurface::Asphalt,
            dress,
            lit: crate::RoadLit::Unknown,
            condition: Default::default(),
        }];
        let road = 10.0 + ROAD_LIFT_M;
        let ix = PavementIndex::new(&p);
        let h = |x: f64, z: f64| ix.height(x, z);
        // On the carriageway and beyond the sidewalk: none.
        assert_eq!(h(150.0, 500.0), None);
        assert_eq!(h(150.0, 497.5), None, "still the road");
        assert_eq!(h(150.0, 494.5), None, "beyond it");
        // The right side has no sidewalk.
        assert_eq!(h(150.0, 504.0), None);
        // On it: the kerb up, then falling towards the road.
        let at_kerb = h(150.0, 496.9).unwrap();
        assert!(
            (at_kerb - (road + 0.12 + 0.1 * 0.02)).abs() < 1e-6,
            "{at_kerb}"
        );
        let outer = h(150.0, 495.1).unwrap();
        assert!(outer > at_kerb && outer - road < 0.17, "{outer}");
        // A junction zone at the start: the kerb tapers to nothing.
        let tile = p.tiles.get_mut(&TileKey { x: 0, z: 0 }).unwrap();
        tile.roads[0].dress.junction_m = [10.0, 0.0];
        let ix = PavementIndex::new(&p);
        let h = |x: f64, z: f64| ix.height(x, z);
        assert_eq!(h(105.0, 496.5), None, "in the junction");
        let ramp = h(111.0, 496.9).unwrap();
        assert!(ramp - road < 0.07 && ramp > road, "{ramp}");
        assert!((h(150.0, 496.9).unwrap() - at_kerb).abs() < 1e-9);
        // Far from any sidewalk (another bucket): none.
        assert_eq!(h(900.0, 100.0), None);
        assert!(!ix.is_empty() && PavementIndex::new(&package()).is_empty());
    }

    /// The time zone section (spec §14 Phase 9): written, read back, and
    /// absent in older packages (which still read).
    #[test]
    fn time_zone_round_trips_and_is_optional() {
        let p = WorldPackage {
            time_zone: Some("Europe/Vaduz".into()),
            ..package()
        };
        let b = p.to_bytes();
        assert_eq!(&b[..8], MAGIC_V2);
        let back = WorldPackage::from_bytes(&b).unwrap();
        assert_eq!(back.time_zone.as_deref(), Some("Europe/Vaduz"));
        assert_eq!(back, p);
        assert!(
            section_sizes(&b)
                .iter()
                .any(|(t, n)| t == TIME_ZONE_TAG && *n == 12)
        );
        let old = WorldPackage::from_bytes(&package().to_bytes()).unwrap();
        assert_eq!(old.time_zone, None);
    }

    /// Spec 4.7.3 KP: a UTM package records its projection in `PROJ` and
    /// reads back with it, whole and streamed; packages with the local
    /// rule (all worlds built before) are written byte for byte as before
    /// and read with the local rule around their origin.
    #[test]
    fn the_projection_section_round_trips_and_is_optional() {
        let old = package();
        let old_bytes = old.to_bytes();
        assert!(
            !section_sizes(&old_bytes)
                .iter()
                .any(|(t, _)| t == PROJECTION_TAG)
        );
        let read = WorldPackage::from_bytes(&old_bytes).unwrap();
        assert_eq!(read.projection, None);
        assert_eq!(read.projection(), Projection::local(47.15, 9.55));
        // The local rule set explicitly changes nothing.
        let mut local = old.clone();
        local.set_projection(Projection::local(47.15, 9.55));
        assert_eq!(local.to_bytes(), old_bytes);
        // UTM: the section, the origin of the frame, read back.
        let utm = Projection::utm_around(47.15, 9.55);
        let mut p = old.clone();
        p.set_projection(utm);
        assert_eq!(p.origin, utm.origin());
        let bytes = p.to_bytes();
        assert!(
            section_sizes(&bytes)
                .iter()
                .any(|(t, _)| t == PROJECTION_TAG)
        );
        let back = WorldPackage::from_bytes(&bytes).unwrap();
        assert_eq!(back.projection(), utm);
        assert_eq!(back, p);
        // Streamed (the desktop's and the browser's tiles around the
        // rider): the base has it too.
        let chunks = crate::manifest::package_chunks(&bytes).unwrap();
        let header = &chunks.iter().find(|(n, _)| n == "header").unwrap().1;
        let start = chunks
            .iter()
            .find(|(n, _)| n == "sections")
            .unwrap()
            .1
            .start;
        let s = StreamedPackage::from_parts(&bytes[header.clone()], &bytes[start..]).unwrap();
        assert_eq!(s.base().projection(), utm);
        // A neighbour's skeleton read from its header and the chunks of
        // SKELETON_SECTIONS only (the desktop's streamed neighbours, S-1),
        // and the far meshes' package keep it as well.
        let mut parts: Vec<_> = chunks
            .iter()
            .filter(|(n, _)| {
                n == "sections"
                    || n.strip_prefix("section ").is_some_and(|t| {
                        let t = t.split('#').next().unwrap_or(t).as_bytes();
                        WorldPackage::SKELETON_SECTIONS
                            .iter()
                            .any(|s| s.as_slice() == t)
                    })
            })
            .map(|(_, r)| r.clone())
            .collect();
        parts.sort_by_key(|r| r.start);
        let sections: Vec<u8> = parts
            .iter()
            .flat_map(|r| bytes[r.clone()].to_vec())
            .collect();
        let skeleton = WorldPackage::skeleton_from_parts(
            &bytes[header.clone()],
            p.tiles.keys().copied(),
            &sections,
        )
        .unwrap();
        assert_eq!(skeleton.projection(), utm);
        assert_eq!(
            WorldPackage::skeleton_from_bytes(&bytes)
                .unwrap()
                .projection(),
            utm
        );
        assert_eq!(s.far_package(BTreeMap::new(), 2).projection(), utm);
        // A newer projection layout is refused, not misplaced.
        let mut payload = Vec::new();
        write_projection(&utm, &mut payload);
        payload[0] = 9;
        assert!(read_projection(&payload).is_err());
    }

    #[test]
    fn routes_section_round_trip() {
        let route = GraphRoute {
            name: "Rund um Vaduz".into(),
            steps: vec![
                RouteStep::Edge {
                    id: EdgeId(u64::MAX - 1),
                    from_m: 12.5,
                    to_m: 200.0,
                },
                RouteStep::Turnaround,
                RouteStep::Edge {
                    id: EdgeId(u64::MAX - 1),
                    from_m: 200.0,
                    to_m: 0.0,
                },
            ],
            is_loop: true,
            off_road: Default::default(),
        };
        let mut p = WorldPackage {
            graph: Some(graph().into()),
            ..package()
        };
        p.put_route(route.clone());
        p.put_route(GraphRoute {
            name: "other".into(),
            ..route.clone()
        });
        // Same name (any case): replaced.
        p.put_route(GraphRoute {
            name: "RUND UM VADUZ".into(),
            ..route.clone()
        });
        assert_eq!(p.routes.len(), 2);
        let back = WorldPackage::from_bytes(&p.to_bytes()).unwrap();
        assert_eq!(back, p);
        assert_eq!(back.route("rund um vaduz").unwrap().steps, route.steps);
        assert!(back.route("nope").is_none());
        // Routes alone make a version 2 package too.
        let only = WorldPackage {
            routes: vec![route],
            ..package()
        };
        let b = only.to_bytes();
        assert_eq!(&b[..8], MAGIC_V2);
        assert_eq!(WorldPackage::from_bytes(&b).unwrap(), only);
        let mut bad = Vec::new();
        write_routes(&p.routes, &mut bad);
        bad.push(0);
        assert!(read_routes(&bad).is_err());
    }

    /// A small graph with every kind of attribute (heights exact in f32).
    pub(crate) fn graph() -> RoadGraph {
        let edge = |id: u64, from: u32, to: u32| Edge {
            id: EdgeId(id),
            from: VertexId(from),
            to: VertexId(to),
            points: vec![[0.5, -1.25], [100.125, 7.0], [200.0, 0.0]],
            class: RoadClass::Tertiary,
            name: None,
            width_m: 6.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: 42,
            profile: vec![450.5, 451.25, 452.0],
        };
        RoadGraph {
            vertices: vec![[0.5, -1.25], [200.0, 0.0], [300.0, 50.0]],
            edges: vec![
                edge(u64::MAX - 1, 0, 1),
                Edge {
                    name: Some("Landstrasse".into()),
                    class: RoadClass::Primary,
                    bridge: true,
                    oneway: Oneway::Backward,
                    bike: crate::graph::BikeAccess::NoBicycles,
                    ..edge(7, 1, 2)
                },
                Edge {
                    dead_end_m: Some(812.5),
                    boundary: true,
                    tunnel: true,
                    oneway: Oneway::Forward,
                    name: Some("Größe".into()),
                    profile: Vec::new(),
                    bike: crate::graph::BikeAccess::Dismount,
                    ..edge(8, 2, 0)
                },
            ],
            boundary_vertices: [VertexId(2)].into_iter().collect(),
        }
    }

    #[test]
    fn version_2_carries_the_road_graph() {
        let p = WorldPackage {
            graph: Some(graph().into()),
            ..package()
        };
        let bytes = p.to_bytes();
        assert_eq!(&bytes[..8], MAGIC_V2);
        assert_eq!(WorldPackage::from_bytes(&bytes).unwrap(), p);
        // Without a graph it stays version 1, byte for byte the old format,
        // and version 2 has the same layout up to the sections.
        let v1 = package().to_bytes();
        assert_eq!(&v1[..8], MAGIC);
        assert_eq!(WorldPackage::from_bytes(&v1).unwrap().graph, None);
        assert_eq!(&bytes[8..v1.len()], &v1[8..]);
        // Truncated graph sections and bad references are rejected.
        assert!(WorldPackage::from_bytes(&bytes[..bytes.len() - 3]).is_err());
        let mut bad = graph();
        bad.edges[0].to = VertexId(99);
        let mut b = Vec::new();
        write_graph(&bad, &mut b);
        assert!(read_graph(&b).unwrap_err().contains("out of range"));
        // A newer version is reported as such.
        let mut v3 = bytes.clone();
        v3[7] = b'3';
        assert!(
            WorldPackage::from_bytes(&v3)
                .unwrap_err()
                .contains("please update")
        );
    }

    /// Road surfaces (section `RSRF`): written only where a strip differs
    /// from its category's default, read back onto the strips, skipped by
    /// readers that do not know it (they see the default).
    #[test]
    fn road_surfaces_round_trip_and_default_packages_have_no_section() {
        let plain = package();
        assert_eq!(&plain.to_bytes()[..8], MAGIC, "no section by default");
        let mut p = package();
        p.tiles
            .get_mut(&TileKey { x: 1, z: 0 })
            .unwrap()
            .roads
            .push(RoadStrip {
                class: RoadClass::Track,
                width_m: 3.0,
                points: vec![[1001.0, 2.0, 3.0], [1004.0, 5.0, 6.0]],
                surface: RoadSurface::Dirt,
                dress: RoadDress::of_class(RoadClass::Track, 3.0),
                lit: crate::RoadLit::Unknown,
                condition: Default::default(),
            });
        p.tiles.get_mut(&TileKey { x: 0, z: 0 }).unwrap().roads[0].surface = RoadSurface::Paving;
        let b = p.to_bytes();
        assert_eq!(&b[..8], MAGIC_V2);
        let back = WorldPackage::from_bytes(&b).unwrap();
        assert_eq!(back, p);
        assert_eq!(
            section_sizes(&b)
                .iter()
                .filter(|(t, _)| t == ROAD_SURFACE_TAG)
                .count(),
            1
        );
        // Only the two changed tiles are in the section.
        let sections = section_sizes(&b);
        let (_, len) = sections
            .iter()
            .find(|(t, _)| t == ROAD_SURFACE_TAG)
            .unwrap();
        assert_eq!(*len, 4 + (12 + 1) + (12 + 2));
        // An old reader skips the section: every strip has its default.
        let mut old = b.clone();
        let at = old.windows(4).rposition(|w| w == ROAD_SURFACE_TAG).unwrap();
        old[at..at + 4].copy_from_slice(b"XXXX");
        let old = WorldPackage::from_bytes(&old).unwrap();
        for t in old.tiles.values() {
            for s in &t.roads {
                assert_eq!(s.surface, RoadSurface::of_class(s.class));
            }
        }
        // A section that does not match the strips is rejected.
        let mut bad = b.clone();
        let n = bad.len();
        bad[n - 1] = 9;
        assert!(WorldPackage::from_bytes(&bad).is_err());
    }

    /// Spec 18E T11: one section's payload is swapped (or appended) and
    /// every other byte stays as it was.
    #[test]
    fn replace_section_keeps_every_other_byte() {
        use crate::traffic::{EdgeRules, TrafficData};
        let mut p = package();
        p.time_zone = Some("Europe/Vaduz".into());
        let mut t = TrafficData::default();
        t.edges.insert(
            EdgeId(7),
            EdgeRules::implied(RoadClass::Secondary, crate::traffic::Country::Li, false),
        );
        p.traffic = Some(Arc::new(t.clone()));
        let b = p.to_bytes();
        t.edges.get_mut(&EdgeId(7)).unwrap().flow = 2.5;
        let mut payload = Vec::new();
        write_traffic(&t, &mut payload);
        let swapped = replace_section(&b, TRAFFIC_TAG, &payload).unwrap();
        let mut q = p.clone();
        q.traffic = Some(Arc::new(t.clone()));
        assert_eq!(swapped, q.to_bytes(), "the same as a full write");
        assert_eq!(
            WorldPackage::from_bytes(&swapped)
                .unwrap()
                .traffic
                .as_deref(),
            Some(&t)
        );
        // Only the flow bytes differ.
        let diff: Vec<usize> = (0..b.len()).filter(|&i| b[i] != swapped[i]).collect();
        assert!(!diff.is_empty() && diff.len() <= 2, "{diff:?}");
        // A package without the section gets it at the end.
        let mut plain = package();
        plain.time_zone = Some("Europe/Vaduz".into());
        let pb = plain.to_bytes();
        let added = replace_section(&pb, TRAFFIC_TAG, &payload).unwrap();
        let back = WorldPackage::from_bytes(&added).unwrap();
        assert_eq!(back.traffic.as_deref(), Some(&t));
        assert_eq!(section_sizes(&added).len(), section_sizes(&pb).len() + 1);
        // Version 1 has no sections to replace.
        let v1b = package().to_bytes();
        assert_eq!(&v1b[..8], MAGIC);
        assert!(replace_section(&v1b, TRAFFIC_TAG, &payload).is_err());
    }

    /// Spec §14 Phase 9 S2: the roads' `lit` state (section `LITR`) is
    /// added without a new version: it round-trips (also streamed), a
    /// package without it has no section, older readers skip it.
    #[test]
    fn road_lit_states_round_trip_as_an_optional_section() {
        let plain = package();
        assert!(
            section_sizes(&plain.to_bytes())
                .iter()
                .all(|(t, _)| t != crate::lamps::ROAD_LIT_TAG)
        );
        let mut p = package();
        p.tiles.get_mut(&TileKey { x: 0, z: 0 }).unwrap().roads[0].lit = crate::RoadLit::Yes;
        let b = p.to_bytes();
        let back = WorldPackage::from_bytes(&b).unwrap();
        assert_eq!(back, p);
        assert_eq!(
            back.tiles[&TileKey { x: 0, z: 0 }].roads[0].lit,
            crate::RoadLit::Yes
        );
        let mut old = b.clone();
        let at = old
            .windows(4)
            .rposition(|w| w == crate::lamps::ROAD_LIT_TAG)
            .unwrap();
        old[at..at + 4].copy_from_slice(b"XXXX");
        let old = WorldPackage::from_bytes(&old).unwrap();
        assert!(
            old.tiles
                .values()
                .flat_map(|t| &t.roads)
                .all(|s| s.lit == crate::RoadLit::Unknown)
        );
    }

    /// Spec §4.6 *Road damage*: OSM `smoothness`, `tracktype` and the
    /// surface value (section `RCND`) are only added: they round-trip, a
    /// package without them has no section, older readers skip it and the
    /// strips read as unknown (estimated).
    #[test]
    fn road_conditions_round_trip_as_an_optional_section() {
        use crate::road_condition::{Smoothness, SurfaceKind};
        assert!(
            section_sizes(&package().to_bytes())
                .iter()
                .all(|(t, _)| t != ROAD_CONDITION_TAG)
        );
        let mut p = package();
        let c = RoadCondition {
            smoothness: Smoothness::Bad,
            tracktype: 2,
            kind: SurfaceKind::Concrete,
        };
        p.tiles.get_mut(&TileKey { x: 0, z: 0 }).unwrap().roads[0].condition = c;
        let b = p.to_bytes();
        let back = WorldPackage::from_bytes(&b).unwrap();
        assert_eq!(back, p);
        assert_eq!(back.tiles[&TileKey { x: 0, z: 0 }].roads[0].condition, c);
        let mut old = b.clone();
        let at = old
            .windows(4)
            .rposition(|w| w == ROAD_CONDITION_TAG)
            .unwrap();
        old[at..at + 4].copy_from_slice(b"XXXX");
        let old = WorldPackage::from_bytes(&old).unwrap();
        assert!(
            old.tiles
                .values()
                .flat_map(|t| &t.roads)
                .all(|s| s.condition.is_unknown())
        );
    }

    /// Spec §14 Phase 12 K3: the obstacles (section `OBST`) round-trip,
    /// also in a skeleton and a streamed base; older readers skip them.
    #[test]
    fn obstacles_round_trip_as_an_optional_section() {
        use crate::obstacles::{
            LineObstacle, ObstacleKind, Obstacles, PointObstacle, ROAD_BARRIER, TileObstacles,
        };
        assert!(
            section_sizes(&package().to_bytes())
                .iter()
                .all(|(t, _)| t != OBSTACLES_TAG)
        );
        let mut o = Obstacles::new(1000.0);
        o.tiles.insert(
            TileKey { x: 0, z: 0 },
            TileObstacles {
                points: vec![PointObstacle {
                    kind: ObstacleKind::Gate,
                    flags: ROAD_BARRIER,
                    pos: [1.5, 2.5],
                    angle: 0.0,
                    width_m: 4.0,
                    height_m: 1.2,
                }],
                lines: vec![LineObstacle {
                    kind: ObstacleKind::Wall,
                    flags: 0,
                    height_m: 1.5,
                    points: vec![[0.0, 0.0], [10.0, 0.0]],
                }],
                trees: Vec::new(),
            },
        );
        let p = WorldPackage {
            obstacles: Some(o),
            places: None,
            junctions: None,
            ..package()
        };
        let b = p.to_bytes();
        let back = WorldPackage::from_bytes(&b).unwrap();
        assert_eq!(back, p);
        let skeleton = WorldPackage::skeleton_from_bytes(&b).unwrap();
        assert_eq!(skeleton.obstacles, p.obstacles);
        let mut old = b.clone();
        let at = old.windows(4).rposition(|w| w == OBSTACLES_TAG).unwrap();
        old[at..at + 4].copy_from_slice(b"XXXX");
        assert_eq!(WorldPackage::from_bytes(&old).unwrap().obstacles, None);
        // A newer layout is skipped, not fatal.
        let mut newer = b.clone();
        newer[at + 12] = 99;
        assert_eq!(WorldPackage::from_bytes(&newer).unwrap().obstacles, None);
    }

    #[test]
    fn places_round_trip_are_in_skeletons_and_old_packages_load_without_them() {
        use crate::places::{OsmElement, Place, PlaceKind, Places};
        let places = Places::new(vec![Place {
            kind: PlaceKind::Village,
            rank: 2,
            pos: [12.0, -8.5],
            name: "Ada Dorf".into(),
            names: vec![("en".into(), "Ada Village".into())],
            population: Some(640),
            capital: None,
            area: false,
            element: OsmElement::Node,
            osm_id: 42,
        }]);
        // A package without the section (as every package before v4.77)
        // loads with no places, and gains none by a round trip.
        let old = package().to_bytes();
        let loaded = WorldPackage::from_bytes(&old).unwrap();
        assert_eq!(loaded.places, None);
        assert_eq!(loaded.to_bytes(), old);
        let p = WorldPackage {
            places: Some(places),
            ..package()
        };
        let b = p.to_bytes();
        assert_eq!(WorldPackage::from_bytes(&b).unwrap(), p);
        let skeleton = WorldPackage::skeleton_from_bytes(&b).unwrap();
        assert_eq!(skeleton.places, p.places);
        // Readers that do not know the tag skip it.
        let mut older = b.clone();
        let at = older.windows(4).rposition(|w| w == PLACES_TAG).unwrap();
        older[at..at + 4].copy_from_slice(b"XXXX");
        assert_eq!(WorldPackage::from_bytes(&older).unwrap().places, None);
        // A newer layout is skipped, not fatal.
        let mut newer = b.clone();
        newer[at + 12] = 99;
        assert_eq!(WorldPackage::from_bytes(&newer).unwrap().places, None);
        // The other sections are untouched by adding it.
        let sizes: Vec<_> = section_sizes(&b)
            .into_iter()
            .filter(|(t, _)| t != PLACES_TAG)
            .collect();
        assert_eq!(sizes, section_sizes(&old));
    }

    #[test]
    fn landmarks_round_trip_and_readers_without_them_keep_the_places() {
        use crate::landmarks::{Landmark, LandmarkKind, parse_direction};
        use crate::places::{OsmElement, Place, PlaceKind, Places};
        let town = Place {
            kind: PlaceKind::Town,
            rank: 1,
            pos: [0.0, 0.0],
            name: "Ada Town".into(),
            names: Vec::new(),
            population: None,
            capital: None,
            area: false,
            element: OsmElement::Node,
            osm_id: 7,
        };
        let peak = Landmark {
            kind: LandmarkKind::Peak,
            pos: [300.0, -900.0],
            ele: Some(2450.0),
            ele_from_terrain: false,
            direction: None,
            name: "Pico Bea".into(),
            names: Vec::new(),
            element: OsmElement::Node,
            osm_id: 8,
        };
        let view = Landmark {
            kind: LandmarkKind::Viewpoint,
            name: String::new(),
            direction: parse_direction("W"),
            osm_id: 9,
            ..peak.clone()
        };
        let only_places = WorldPackage {
            places: Some(Places::new(vec![town.clone()])),
            ..package()
        };
        let p = WorldPackage {
            places: Some(Places::new(vec![town]).with_landmarks(vec![view, peak])),
            ..package()
        };
        let b = p.to_bytes();
        let back = WorldPackage::from_bytes(&b).unwrap();
        assert_eq!(back, p);
        assert_eq!(back.places.as_ref().unwrap().landmarks[0].name, "Pico Bea");
        let skeleton = WorldPackage::skeleton_from_bytes(&b).unwrap();
        assert_eq!(skeleton.places, p.places);
        // An older reader (the tag unknown) keeps the places as they were.
        let mut older = b.clone();
        let at = older.windows(4).rposition(|w| w == LANDMARKS_TAG).unwrap();
        older[at..at + 4].copy_from_slice(b"XXXX");
        assert_eq!(
            WorldPackage::from_bytes(&older).unwrap().places,
            only_places.places
        );
        // A newer layout is skipped, not fatal.
        let mut newer = b.clone();
        newer[at + 12] = 99;
        assert_eq!(
            WorldPackage::from_bytes(&newer).unwrap().places,
            only_places.places
        );
        // Adding them leaves every other section as it was.
        let sizes: Vec<_> = section_sizes(&b)
            .into_iter()
            .filter(|(t, _)| t != LANDMARKS_TAG)
            .collect();
        assert_eq!(sizes, section_sizes(&only_places.to_bytes()));
    }

    #[test]
    fn unknown_sections_are_skipped() {
        let p = WorldPackage {
            graph: Some(graph().into()),
            ..package()
        };
        let mut b = p.to_bytes();
        // Patch the section count to 2 and append an unknown section.
        let count_at = package().to_bytes().len();
        b[count_at..count_at + 4].copy_from_slice(&2u32.to_le_bytes());
        b.extend_from_slice(b"XTRA");
        b.extend(3u64.to_le_bytes());
        b.extend([1, 2, 3]);
        assert_eq!(WorldPackage::from_bytes(&b).unwrap(), p);
    }

    #[test]
    fn land_use_and_buildings_sections_round_trip_and_old_readers_skip_them() {
        use crate::buildings::{Building, BuildingKind, Roof};
        let mut classes = vec![crate::landuse::LandClass::Forest; 4];
        classes[3] = crate::landuse::LandClass::Water;
        let landuse = LandUse {
            cells: 2,
            tiles: BTreeMap::from([(
                TileKey { x: 0, z: 0 },
                crate::landuse::LandUseTile {
                    classes,
                    water: vec![(8, 3.5)],
                },
            )]),
        };
        let buildings = Buildings::from([(
            TileKey { x: 1, z: 0 },
            vec![Building {
                kind: BuildingKind::House,
                outline: vec![
                    [1010.0, 10.0],
                    [1020.0, 10.0],
                    [1020.0, 18.0],
                    [1010.0, 18.0],
                ],
                holes: vec![],
                base_y: 99.5,
                eave_y: 106.0,
                roof: Roof::Gabled { height_m: 3.0 },
                tags: Default::default(),
                parts: Default::default(),
            }],
        )]);
        // Land use alone already makes a version 2 package.
        let only = WorldPackage {
            landuse: Some(landuse.clone()),
            ..package()
        };
        let b = only.to_bytes();
        assert_eq!(&b[..8], MAGIC_V2);
        assert_eq!(WorldPackage::from_bytes(&b).unwrap(), only);
        let full = WorldPackage {
            graph: Some(graph().into()),
            landuse: Some(landuse),
            buildings: Some(buildings),
            ..package()
        };
        let mut b = full.to_bytes();
        assert_eq!(WorldPackage::from_bytes(&b).unwrap(), full);
        // A reader that knows only the road graph (the builds before these
        // sections) sees them as unknown tags: rename them and read again.
        for tag in [LANDUSE_TAG, crate::buildings::BUILDINGS_TAG] {
            let at = b.windows(4).rposition(|w| w == tag).unwrap();
            b[at] = b'x';
        }
        let tags: Vec<[u8; 4]> = section_sizes(&full.to_bytes())
            .iter()
            .map(|s| s.0)
            .collect();
        assert_eq!(
            tags,
            vec![*GRAPH_TAG, *LANDUSE_TAG, *crate::buildings::BUILDINGS_TAG]
        );
        assert!(section_sizes(&package().to_bytes()).is_empty());
        let old = WorldPackage::from_bytes(&b).unwrap();
        assert_eq!(old.tiles, full.tiles);
        assert_eq!(old.graph, full.graph);
        assert_eq!((old.landuse, old.buildings), (None, None));
    }

    /// Building tags (section `BTAG`, spec §14 Phase 8 T4) come back on
    /// their buildings; a reader that does not know the section sees the
    /// plain `BLDG` buildings; an unknown layout is skipped, not fatal.
    #[test]
    fn building_tags_section_round_trips_and_is_optional() {
        use crate::buildings::{Building, BuildingKind, BuildingTags, Roof, RoofShape};
        let house = |tags| Building {
            kind: BuildingKind::House,
            outline: vec![[10.0, 10.0], [20.0, 10.0], [20.0, 18.0], [10.0, 18.0]],
            holes: vec![],
            base_y: 99.5,
            eave_y: 106.0,
            roof: Roof::Gabled { height_m: 3.0 },
            tags,
            parts: Default::default(),
        };
        let hipped = BuildingTags {
            roof_shape: Some(RoofShape::Hipped),
            levels: Some(2),
            ..Default::default()
        };
        let p = WorldPackage {
            buildings: Some(Buildings::from([(
                TileKey { x: 0, z: 0 },
                vec![house(BuildingTags::default()), house(hipped)],
            )])),
            ..package()
        };
        let b = p.to_bytes();
        assert_eq!(WorldPackage::from_bytes(&b).unwrap(), p);
        let tags: Vec<[u8; 4]> = section_sizes(&b).iter().map(|s| s.0).collect();
        assert_eq!(tags, vec![*BUILDINGS_TAG, *BUILDING_TAGS_TAG]);
        let plain = |p: &WorldPackage| {
            let mut q = p.clone();
            for l in q.buildings.as_mut().unwrap().values_mut() {
                for b in l {
                    b.tags = BuildingTags::default();
                }
            }
            q
        };
        // An old reader: the section is unknown.
        let mut old = b.clone();
        let at = old
            .windows(4)
            .rposition(|w| w == BUILDING_TAGS_TAG)
            .unwrap();
        old[at] = b'x';
        assert_eq!(WorldPackage::from_bytes(&old).unwrap(), plain(&p));
        // A newer layout: skipped.
        let mut newer = b.clone();
        let at = newer
            .windows(4)
            .rposition(|w| w == BUILDING_TAGS_TAG)
            .unwrap();
        newer[at + 12..at + 16].copy_from_slice(&7u32.to_le_bytes());
        assert_eq!(WorldPackage::from_bytes(&newer).unwrap(), plain(&p));
        // Without tags there is no section.
        let q = plain(&p);
        let tags: Vec<[u8; 4]> = section_sizes(&q.to_bytes()).iter().map(|s| s.0).collect();
        assert_eq!(tags, vec![*BUILDINGS_TAG]);
    }

    /// Building parts (section `BPRT`, spec §14 Phase 8 T4 v3.26) come
    /// back on their buildings; a reader that does not know the section
    /// (or a newer layout of it) gets the outline buildings alone.
    #[test]
    fn building_parts_section_round_trips_and_old_readers_skip_it() {
        use crate::buildings::{
            BUILDING_PARTS_TAG, Building, BuildingKind, BuildingParts, BuildingTags, Roof,
        };
        let outline = Building {
            kind: BuildingKind::Religious,
            outline: vec![[10.0, 10.0], [40.0, 10.0], [40.0, 22.0], [10.0, 22.0]],
            holes: vec![],
            base_y: 99.5,
            eave_y: 112.0,
            roof: Roof::Gabled { height_m: 6.0 },
            tags: BuildingTags::default(),
            parts: Default::default(),
        };
        let tower = Building {
            outline: vec![[10.0, 12.0], [16.0, 12.0], [16.0, 18.0], [10.0, 18.0]],
            eave_y: 130.0,
            ..outline.clone()
        };
        let church = Building {
            parts: BuildingParts {
                list: vec![tower],
                cover: false,
            },
            ..outline.clone()
        };
        let p = WorldPackage {
            buildings: Some(Buildings::from([(
                TileKey { x: 0, z: 0 },
                vec![outline.clone(), church],
            )])),
            ..package()
        };
        let b = p.to_bytes();
        assert_eq!(WorldPackage::from_bytes(&b).unwrap(), p);
        let tags: Vec<[u8; 4]> = section_sizes(&b).iter().map(|s| s.0).collect();
        assert_eq!(tags, vec![*BUILDINGS_TAG, *BUILDING_PARTS_TAG]);
        let bare = WorldPackage {
            buildings: Some(Buildings::from([(
                TileKey { x: 0, z: 0 },
                vec![outline.clone(), outline],
            )])),
            ..package()
        };
        // An old reader: the section is unknown, the outline stays.
        let mut old = b.clone();
        let at = old
            .windows(4)
            .rposition(|w| w == BUILDING_PARTS_TAG)
            .unwrap();
        old[at] = b'x';
        assert_eq!(WorldPackage::from_bytes(&old).unwrap(), bare);
        // A newer layout: skipped.
        let mut newer = b.clone();
        newer[at + 12..at + 16].copy_from_slice(&9u32.to_le_bytes());
        assert_eq!(WorldPackage::from_bytes(&newer).unwrap(), bare);
    }

    #[test]
    fn look_sections_round_trip_and_old_readers_skip_them() {
        use crate::look::{PALETTE_TAG, ROOFS_TAG, SEASONS_TAG};
        let look = crate::look::tests::sample_look();
        let full = WorldPackage {
            graph: Some(graph().into()),
            look: look.clone(),
            ..package()
        };
        let b = full.to_bytes();
        assert_eq!(WorldPackage::from_bytes(&b).unwrap(), full);
        let tags: Vec<[u8; 4]> = section_sizes(&b).iter().map(|s| s.0).collect();
        assert_eq!(
            tags,
            vec![*GRAPH_TAG, *PALETTE_TAG, *ROOFS_TAG, *SEASONS_TAG]
        );
        // A skeleton keeps the sources and the palette (credits), not the
        // per-tile roof colours and tint maps.
        let skel = WorldPackage::skeleton_from_bytes(&b).unwrap();
        assert_eq!(skel.look.palette, look.palette);
        assert!(skel.look.roofs.is_none() && skel.look.seasons.is_none());
        // A reader from before T3 sees unknown tags: the rest is unchanged.
        let mut old_b = b.clone();
        for tag in [PALETTE_TAG, ROOFS_TAG, SEASONS_TAG] {
            let at = old_b.windows(4).rposition(|w| w == tag).unwrap();
            old_b[at] = b'x';
        }
        let old = WorldPackage::from_bytes(&old_b).unwrap();
        assert!(old.look.is_empty());
        assert_eq!(
            old,
            WorldPackage {
                look: Default::default(),
                ..full.clone()
            }
        );
        // Without a look a package is written exactly as before.
        let plain = WorldPackage {
            graph: Some(graph().into()),
            ..package()
        };
        assert_eq!(section_sizes(&plain.to_bytes()).len(), 1);
    }

    /// The orthophoto corridor (spec §14 Phase 8 T7): round trip, left out
    /// of a skeleton, skipped by readers from before T7 and when its layout
    /// is newer than this reader.
    #[test]
    fn ortho_section_round_trips_and_old_readers_skip_it() {
        use crate::ortho::ORTHO_TAG;
        let mut look = crate::look::tests::sample_look();
        look.ortho = Some(crate::ortho::tests::sample_corridor());
        let full = WorldPackage {
            graph: Some(graph().into()),
            look,
            ..package()
        };
        let b = full.to_bytes();
        assert_eq!(WorldPackage::from_bytes(&b).unwrap(), full);
        assert!(section_sizes(&b).iter().any(|s| &s.0 == ORTHO_TAG));
        let skel = WorldPackage::skeleton_from_bytes(&b).unwrap();
        assert!(skel.look.ortho.is_none());
        let without = |p: &WorldPackage| WorldPackage {
            look: crate::look::RegionLook {
                ortho: None,
                ..p.look.clone()
            },
            ..p.clone()
        };
        // An old reader: an unknown tag.
        let mut old_b = b.clone();
        let at = old_b.windows(4).rposition(|w| w == ORTHO_TAG).unwrap();
        old_b[at] = b'x';
        assert_eq!(WorldPackage::from_bytes(&old_b).unwrap(), without(&full));
        // A newer layout of the section: skipped, the rest is read.
        let mut newer = b.clone();
        newer[at + 12] = 9;
        assert_eq!(WorldPackage::from_bytes(&newer).unwrap(), without(&full));
    }

    /// The forest cover (spec §14 Phase 8 T3): round trip, left out of a
    /// skeleton, skipped by readers from before it and when its layout is
    /// newer than this reader; without it the trees keep the fallback.
    #[test]
    fn forest_section_round_trips_and_old_readers_skip_it() {
        use crate::forest::FOREST_TAG;
        let mut look = crate::look::tests::sample_look();
        look.forest = Some(crate::forest::tests::sample_forest());
        let full = WorldPackage {
            graph: Some(graph().into()),
            look,
            ..package()
        };
        let b = full.to_bytes();
        assert_eq!(WorldPackage::from_bytes(&b).unwrap(), full);
        assert!(section_sizes(&b).iter().any(|s| &s.0 == FOREST_TAG));
        assert!(
            WorldPackage::skeleton_from_bytes(&b)
                .unwrap()
                .look
                .forest
                .is_none()
        );
        let without = |p: &WorldPackage| WorldPackage {
            look: crate::look::RegionLook {
                forest: None,
                ..p.look.clone()
            },
            ..p.clone()
        };
        let mut old_b = b.clone();
        let at = old_b.windows(4).rposition(|w| w == FOREST_TAG).unwrap();
        old_b[at] = b'x';
        let old = WorldPackage::from_bytes(&old_b).unwrap();
        assert_eq!(old, without(&full));
        let mut newer = b.clone();
        newer[at + 12] = 9;
        assert_eq!(WorldPackage::from_bytes(&newer).unwrap(), without(&full));
        // Readers without the section: no measured leaf type anywhere.
        assert_eq!(crate::trees::measured_leaf(&old, 100.0, 300.0), None);
        assert!(crate::trees::measured_leaf(&full, 100.0, 300.0).is_some());
    }

    #[test]
    fn region_section_round_trip_and_old_readers_skip_it() {
        let mut region = PackageRegion::bbox(47.0, 9.4, 47.2, 9.6);
        region
            .outer
            .push(vec![(47.0, 9.4), (47.2, 9.4), (47.1, 9.6)]);
        let p = WorldPackage {
            graph: Some(graph().into()),
            region: Some(region.clone()),
            ..package()
        };
        let mut b = p.to_bytes();
        assert_eq!(&b[..8], MAGIC_V2);
        let back = WorldPackage::from_bytes(&b).unwrap();
        assert_eq!(back.region, Some(region));
        // A reader from before the section sees an unknown tag.
        let at = b.windows(4).rposition(|w| w == REGION_TAG).unwrap();
        b[at] = b'x';
        let old = WorldPackage::from_bytes(&b).unwrap();
        assert_eq!(old.region, None);
        assert_eq!(old.graph, p.graph);
    }

    /// Spec §4.8.6: the bridges section is additive – older readers skip it
    /// and keep everything else.
    #[test]
    fn bridges_section_round_trip_and_old_readers_skip_it() {
        let mut bridges = crate::bridges::Bridges::new();
        bridges.insert(
            TileKey { x: 0, z: 0 },
            vec![crate::bridges::tests::bridge(
                crate::bridges::BridgeStructure::Beam,
                crate::bridges::Railing::Parapet,
            )],
        );
        let p = WorldPackage {
            graph: Some(graph().into()),
            bridges: Some(bridges.clone()),
            ..package()
        };
        let mut b = p.to_bytes();
        let back = WorldPackage::from_bytes(&b).unwrap();
        assert_eq!(back.bridges, Some(bridges));
        let at = b.windows(4).rposition(|w| w == BRIDGES_TAG).unwrap();
        b[at] = b'x';
        let old = WorldPackage::from_bytes(&b).unwrap();
        assert_eq!(old.bridges, None);
        assert_eq!(old.graph, p.graph);
        assert_eq!(old.tiles, p.tiles);
    }

    #[test]
    fn binary_round_trip() {
        let p = package();
        let bytes = p.to_bytes();
        assert_eq!(&bytes[..8], MAGIC);
        assert_eq!(WorldPackage::from_bytes(&bytes).unwrap(), p);
    }

    #[test]
    fn broken_packages_are_rejected() {
        let bytes = package().to_bytes();
        assert!(WorldPackage::from_bytes(&bytes[..bytes.len() - 1]).is_err());
        assert!(WorldPackage::from_bytes(b"OCWPKG99").is_err());
        let mut more = bytes.clone();
        more.push(0);
        assert!(WorldPackage::from_bytes(&more).is_err());
        let mut bad_class = package();
        bad_class.tiles.values_mut().next().unwrap().roads[0].class = RoadClass::Path;
        let mut b = bad_class.to_bytes();
        // Corrupt the class byte of the first road.
        let pos = b
            .windows(4)
            .position(|w| w == 6.5f32.to_le_bytes())
            .unwrap()
            - 1;
        b[pos] = 42;
        assert!(WorldPackage::from_bytes(&b).unwrap_err().contains("class"));
    }

    #[test]
    fn heights_are_bilinear_within_tiles() {
        let p = package();
        assert_eq!(p.spacing_m(), 500.0);
        assert_eq!(p.height(0.0, 0.0), Some(0.0));
        assert_eq!(p.height(500.0, 500.0), Some(11.0));
        assert_eq!(p.height(250.0, 0.0), Some(5.0));
        assert_eq!(p.height(1500.0, 0.0), Some(110.0));
        assert_eq!(p.height(5000.0, 0.0), None);
        assert_eq!(
            TileKey::containing([-1.0, 2500.0], 1000.0),
            TileKey { x: -1, z: 2 }
        );
        assert_eq!(TileKey { x: 0, z: 0 }.ring(TileKey { x: -2, z: 1 }), 2);
    }

    /// Streaming (spec §14 Phase 10 B2): the header, the sections and any
    /// subset of the tile chunks give the package with those tiles, road
    /// surfaces included, equal to the whole file's decode.
    #[test]
    fn a_streamed_package_equals_the_decoded_file() {
        let mut p = WorldPackage {
            time_zone: Some("Europe/Vaduz".into()),
            ..package()
        };
        // A surface that differs from the class default: an RSRF section.
        p.tiles.get_mut(&TileKey { x: 1, z: 0 }).unwrap().roads[0].surface = RoadSurface::Gravel;
        let bytes = p.to_bytes();
        let chunks = crate::manifest::package_chunks(&bytes).unwrap();
        let part = |name: &str| {
            let (_, r) = chunks.iter().find(|(n, _)| n == name).unwrap();
            &bytes[r.clone()]
        };
        let sections_start = chunks
            .iter()
            .find(|(n, _)| n == "sections")
            .unwrap()
            .1
            .start;
        let s = StreamedPackage::from_parts(part("header"), &bytes[sections_start..]).unwrap();
        assert_eq!(s.head.tile_count, 3);
        assert_eq!(s.head.name, "Test");
        assert!(s.base().tiles.is_empty());
        assert_eq!(s.base().time_zone.as_deref(), Some("Europe/Vaduz"));
        let tile = s.read_tile(part("tile 1,0")).unwrap();
        assert_eq!(tile.roads[0].surface, RoadSurface::Gravel);
        let other = s.read_tile(part("tile -1,2")).unwrap();
        let streamed = s.package([tile, other]);
        let mut want = WorldPackage::from_bytes(&bytes).unwrap();
        want.tiles.remove(&TileKey { x: 0, z: 0 });
        assert_eq!(streamed, want);
        assert!(streamed.tile_bytes() > 2 * 9 * 4);
        // Damaged parts are errors, not panics.
        assert!(s.read_tile(&part("tile 1,0")[..20]).is_err());
        assert!(StreamedPackage::from_parts(&part("header")[..10], &[]).is_err());
        let cut = &bytes[sections_start..bytes.len() - 1];
        assert!(StreamedPackage::from_parts(part("header"), cut).is_err());
    }

    /// The browser leaves the road traffic out of the base (spec 14 Phase
    /// 10, 10G; Phase 18 Q9 (b): it shows no road traffic): a section in
    /// `BaseDecode::skip` is stepped over undecoded, the rest is the same,
    /// and the log hears of each step.
    #[test]
    fn a_base_decoded_without_the_traffic_section_and_logged() {
        let traffic = crate::traffic::TrafficData::default();
        let p = WorldPackage {
            time_zone: Some("Europe/Andorra".into()),
            traffic: Some(Arc::new(traffic)),
            ..package()
        };
        let bytes = p.to_bytes();
        let chunks = crate::manifest::package_chunks(&bytes).unwrap();
        assert!(chunks.iter().any(|(n, _)| n == "section TRFC"));
        let range = |name: &str| chunks.iter().find(|(n, _)| n == name).unwrap().1.clone();
        let parts: Vec<Vec<u8>> = chunks
            .iter()
            .filter(|(n, _)| n == "sections" || n.starts_with("section "))
            .map(|(_, r)| bytes[r.clone()].to_vec())
            .collect();
        let header = &bytes[range("header")];
        let whole = StreamedPackage::from_chunks(header, parts.clone()).unwrap();
        assert!(whole.base().traffic.is_some());
        let mut lines = Vec::new();
        let mut log = |l: String| lines.push(l);
        let lean = StreamedPackage::from_chunks_with(
            header,
            parts,
            |_| None,
            &mut BaseDecode {
                skip: vec![*TRAFFIC_TAG],
                log: Some(&mut log),
            },
        )
        .unwrap();
        assert!(lean.base().traffic.is_none());
        assert_eq!(lean.base().time_zone.as_deref(), Some("Europe/Andorra"));
        let mut want = whole.base().clone();
        want.traffic = None;
        assert_eq!(*lean.base(), want);
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("section TRFC (") && l.ends_with("not needed here: skipped")),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("section TZID (") && l.ends_with(") decoded")),
            "{lines:?}"
        );
        assert!(
            !lines
                .iter()
                .any(|l| l.contains("TRFC") && l.ends_with("decoded"))
        );
    }

    /// A streaming client leaves the orthophoto corridor out of the base
    /// (spec §14 Phase 8 T7): the sections without the `ORTC` chunk give
    /// the package without the corridor.
    #[test]
    fn a_streamed_package_without_the_ortho_section() {
        let mut p = WorldPackage {
            time_zone: Some("Europe/Vaduz".into()),
            ..package()
        };
        p.look.ortho = Some(crate::ortho::tests::sample_corridor());
        // The forest cover (FRST, spec §14 Phase 8 T3) streams with the base.
        p.look.forest = Some(crate::forest::tests::sample_forest());
        // Land use, seasonal tints and water lines per tile (10G: a phone
        // indexes or cuts them as their bytes come, the pieces below).
        let mut lu = crate::landuse::tests::landuse();
        let first = lu.tiles.values().next().unwrap().clone();
        for key in p.tiles.keys() {
            lu.tiles.entry(*key).or_insert_with(|| first.clone());
        }
        p.landuse = Some(lu);
        p.look.seasons = Some(crate::look::SeasonalTints {
            cells: 2,
            source: 0,
            seasons: [crate::look::Season::Spring, crate::look::Season::Autumn]
                .map(|season| crate::look::SeasonInfo {
                    season,
                    centre_doy: 100,
                    first_doy: 80,
                    last_doy: 120,
                    scenes: 3,
                })
                .to_vec(),
            class_means: vec![
                vec![(crate::landuse::LandClass::Forest, [10, 80, 20])],
                vec![
                    (crate::landuse::LandClass::Forest, [90, 60, 20]),
                    (crate::landuse::LandClass::Meadow, [120, 110, 40]),
                ],
            ],
            tiles: p
                .tiles
                .keys()
                .enumerate()
                .map(|(i, k)| (*k, vec![vec![i as u8; 3 + i], vec![7; 2]]))
                .collect(),
        });
        let patch = crate::water_detail::fixture(p.tile_size_m, p.samples);
        p.look.water_detail = p.tiles.keys().map(|k| (*k, patch.clone())).collect();
        p.look.water_lines = Some(crate::water_lines::WaterLines {
            tiles: p
                .tiles
                .keys()
                .enumerate()
                .map(|(i, k)| {
                    let line = crate::water_lines::WaterLine {
                        width_m: 2.5,
                        points: (0..=i).map(|j| [j as f32, 1.0, 2.0, 3.0]).collect(),
                    };
                    (*k, vec![line.clone(), line])
                })
                .collect(),
        });
        p.tiles.get_mut(&TileKey { x: 1, z: 0 }).unwrap().roads[0].surface = RoadSurface::Gravel;
        // A lit road (section LITR, spec §14 Phase 9 S2): kept by streaming.
        p.tiles.get_mut(&TileKey { x: 1, z: 0 }).unwrap().roads[0].lit = crate::RoadLit::Yes;
        let bytes = p.to_bytes();
        let chunks = crate::manifest::package_chunks(&bytes).unwrap();
        let header = chunks
            .iter()
            .find(|(n, _)| n == "header")
            .unwrap()
            .1
            .clone();
        let mut sections = Vec::new();
        for (name, r) in &chunks {
            if name == "sections"
                || (name.starts_with("section ")
                    && !STREAM_SKIPPED_SECTIONS
                        .iter()
                        .any(|t| name == &format!("section {}", String::from_utf8_lossy(*t))))
            {
                sections.extend_from_slice(&bytes[r.clone()]);
            }
        }
        assert!(chunks.iter().any(|(n, _)| n == "section ORTC"));
        let s = StreamedPackage::from_parts(&bytes[header.clone()], &sections).unwrap();
        // The same from the chunks one by one, never joined (the iPhone's
        // memory, v5.42) – also with a section split over two chunks and
        // with the sections cut into small pieces; a cut-off end fails.
        let parts: Vec<Vec<u8>> = chunks
            .iter()
            .filter(|(n, _)| {
                n == "sections"
                    || (n.starts_with("section ")
                        && !STREAM_SKIPPED_SECTIONS
                            .iter()
                            .any(|t| n == &format!("section {}", String::from_utf8_lossy(*t))))
            })
            .map(|(_, r)| bytes[r.clone()].to_vec())
            .collect();
        let tiles_of = |s: &StreamedPackage| {
            let t: Vec<Tile> = chunks
                .iter()
                .filter(|(n, _)| n.starts_with("tile "))
                .map(|(_, r)| s.read_tile(&bytes[r.clone()]).unwrap())
                .collect();
            s.package(t)
        };
        let want = tiles_of(&s);
        let by_chunk = StreamedPackage::from_chunks(&bytes[header.clone()], parts.clone()).unwrap();
        // A phone's course: the per-tile parts only for the kept tiles,
        // the same tiles as the whole base gives them.
        let mut course = by_chunk.clone();
        let one: BTreeSet<TileKey> = [TileKey { x: 1, z: 0 }].into();
        course.keep_tiles(&one);
        let t = course
            .read_tile(
                &bytes[chunks
                    .iter()
                    .find(|(n, _)| n == "tile 1,0")
                    .unwrap()
                    .1
                    .clone()],
            )
            .unwrap();
        assert_eq!(t.roads[0].surface, RoadSurface::Gravel, "its surfaces kept");
        assert_eq!(course.base(), &s.base().cut(&one));
        // … and the same when the cut is made while decoding, from the
        // graph and the routes (the phone's start, v5.42).
        let mut asked = false;
        let kept = StreamedPackage::from_chunks_kept(&bytes[header.clone()], parts.clone(), |p| {
            asked = true;
            assert!(p.tiles.is_empty());
            assert_eq!(p.graph.is_some(), s.base().graph.is_some());
            assert_eq!(p.routes, s.base().routes);
            Some(one.clone())
        })
        .unwrap();
        assert!(asked);
        assert_eq!(kept.base(), course.base());
        for piece in [5usize, 64] {
            let small: Vec<Vec<u8>> = sections.chunks(piece).map(<[u8]>::to_vec).collect();
            let p = StreamedPackage::from_chunks_kept(&bytes[header.clone()], small, |p| {
                assert_eq!(p.routes, s.base().routes, "the routes over split chunks");
                assert_eq!(p.graph.is_some(), s.base().graph.is_some());
                Some(one.clone())
            })
            .unwrap();
            assert_eq!(p.base(), course.base(), "pieces of {piece}");
            // The land use indexed as it came, the seasons and water lines
            // cut as they came (10G): the same as cut afterwards.
            let (a, b) = (p.land_use().unwrap(), course.land_use().unwrap());
            assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
            for k in b.keys() {
                assert_eq!(a.tile(k), b.tile(k), "land use of {k:?}");
            }
            assert_eq!(
                p.base().look.seasons.as_ref().unwrap().tiles.len(),
                1,
                "seasons cut to the kept tile"
            );
            assert_eq!(p.base().look.water_lines.as_ref().unwrap().tiles.len(), 1);
            assert_eq!(p.base().look.water_detail.len(), 1);
        }
        let whole =
            StreamedPackage::from_chunks_kept(&bytes[header.clone()], parts.clone(), |_| None)
                .unwrap();
        assert_eq!(whole.base(), by_chunk.base());
        assert!(
            course
                .package([t])
                .tiles
                .contains_key(&TileKey { x: 1, z: 0 })
        );
        let other = chunks
            .iter()
            .find(|(n, _)| n == "tile -1,2")
            .unwrap()
            .1
            .clone();
        let o = course.read_tile(&bytes[other.clone()]).unwrap();
        assert_eq!(
            o,
            StreamedPackage::from_parts(&bytes[header.clone()], &sections)
                .unwrap()
                .read_tile(&bytes[other])
                .unwrap(),
            "the tiles themselves are whole"
        );
        assert_eq!(tiles_of(&by_chunk), want);
        assert_eq!(by_chunk.head.tile_count, s.head.tile_count);
        for piece in [7usize, 100, 4096] {
            let small: Vec<Vec<u8>> = sections.chunks(piece).map(<[u8]>::to_vec).collect();
            let p = StreamedPackage::from_chunks(&bytes[header.clone()], small).unwrap();
            assert_eq!(tiles_of(&p), want, "pieces of {piece}");
        }
        let mut cut = parts.clone();
        let last = cut.last_mut().unwrap();
        last.truncate(last.len() - 1);
        assert!(StreamedPackage::from_chunks(&bytes[header.clone()], cut).is_err());
        assert!(StreamedPackage::from_chunks(&bytes[header.clone()], Vec::new()).is_err());
        assert!(s.base().look.ortho.is_none());
        assert_eq!(s.base().look.forest, p.look.forest);
        assert!(chunks.iter().any(|(n, _)| n == "section FRST"));
        assert_eq!(s.base().time_zone.as_deref(), Some("Europe/Vaduz"));
        // The road surfaces (a section after ORTC) are still there.
        let tile_r = chunks
            .iter()
            .find(|(n, _)| n == "tile 1,0")
            .unwrap()
            .1
            .clone();
        let tile = s.read_tile(&bytes[tile_r]).unwrap();
        assert_eq!(tile.roads[0].surface, RoadSurface::Gravel);
        assert_eq!(tile.roads[0].lit, crate::RoadLit::Yes);
        assert!(chunks.iter().any(|(n, _)| n == "section LITR"));
        // With every chunk the corridor is there.
        let start = chunks
            .iter()
            .find(|(n, _)| n == "sections")
            .unwrap()
            .1
            .start;
        let header = chunks
            .iter()
            .find(|(n, _)| n == "header")
            .unwrap()
            .1
            .clone();
        let all = StreamedPackage::from_parts(&bytes[header], &bytes[start..]).unwrap();
        assert_eq!(all.base().look.ortho, p.look.ortho);
    }

    /// The streamed base and a version with `tiles` (spec §14 Phase 10 B2).
    fn streamed_version(p: &WorldPackage, tiles: &[&str]) -> (StreamedPackage, WorldPackage) {
        let bytes = p.to_bytes();
        let chunks = crate::manifest::package_chunks(&bytes).unwrap();
        let part = |name: &str| {
            let (_, r) = chunks.iter().find(|(n, _)| n == name).unwrap();
            &bytes[r.clone()]
        };
        let start = chunks
            .iter()
            .find(|(n, _)| n == "sections")
            .unwrap()
            .1
            .start;
        let s = StreamedPackage::from_parts(part("header"), &bytes[start..]).unwrap();
        let v = s.package(tiles.iter().map(|t| s.read_tile(part(t)).unwrap()));
        (s, v)
    }

    /// The memory per resident tile (spec §14 Phase 10 B2): a version of a
    /// streamed package keeps the per-tile parts of its tiles and their
    /// neighbours – equal to the whole file's – and not those of tiles
    /// farther away; the road graph is shared, not copied; the sea stays
    /// known when no kept tile has any.
    #[test]
    fn a_streamed_version_keeps_only_the_parts_near_its_tiles() {
        let (k00, k10, far) = (
            TileKey { x: 0, z: 0 },
            TileKey { x: 1, z: 0 },
            TileKey { x: -1, z: 2 },
        );
        let mut p = WorldPackage {
            graph: Some(graph().into()),
            landuse: Some(crate::landuse::tests::landuse()),
            ..package()
        };
        p.look.forest = Some(crate::forest::tests::sample_forest());
        let whole = WorldPackage::from_bytes(&p.to_bytes()).unwrap();
        let (s, v) = streamed_version(&p, &["tile 1,0"]);
        // The base keeps the land use encoded, not decoded.
        assert!(s.base().landuse.is_none());
        assert_eq!(s.land_use().unwrap().len(), 2);
        assert_eq!(v.tiles.keys().copied().collect::<Vec<_>>(), vec![k10]);
        let lu = v.landuse.as_ref().unwrap();
        // The neighbour's land use, as in the file; the far tile's not.
        assert_eq!(
            lu.tiles.get(&k00),
            whole.landuse.as_ref().unwrap().tiles.get(&k00)
        );
        assert!(!lu.tiles.contains_key(&far));
        assert!(
            v.look
                .forest
                .as_ref()
                .unwrap()
                .tiles
                .keys()
                .all(|k| k.ring(k10) <= 1)
        );
        assert_eq!(
            v.look.forest.as_ref().unwrap().sources,
            whole.look.forest.as_ref().unwrap().sources
        );
        // Package-wide parts as they are; one graph for base and version.
        assert_eq!((&v.name, &v.routes), (&whole.name, &whole.routes));
        assert!(Arc::ptr_eq(
            v.graph.as_ref().unwrap(),
            s.base().graph.as_ref().unwrap()
        ));
        // With all tiles the version is the whole file.
        let (_, all) = streamed_version(&p, &["tile 0,0", "tile 1,0", "tile -1,2"]);
        assert_eq!(all, whole);
        // Sea only in the far tile: that tile's land use stays, so the
        // far terrain still draws the sea.
        p.landuse
            .as_mut()
            .unwrap()
            .tiles
            .get_mut(&far)
            .unwrap()
            .water = vec![(0, 0.0)];
        let (_, v) = streamed_version(&p, &["tile 1,0"]);
        let lu = v.landuse.as_ref().unwrap();
        assert!(lu.tiles.contains_key(&far));
        assert!(
            lu.tiles
                .values()
                .any(|t| t.water.iter().any(|w| w.1 == 0.0))
        );
    }
}
