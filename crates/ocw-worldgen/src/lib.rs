//! OSM and elevation import for world packages (spec §4). Used by the
//! `world-builder` tool on the build machines, never by the client.
//!
//! - [`osm`]: OSM data in memory, PBF reading
//! - [`areas`]: OSM areas (closed ways, multipolygons) and waterways
//! - [`admin_areas`]: the area index of the region picker from OSM's administrative boundaries (spec 4.7.4 R-1)
//! - [`landuse`]: land-use classification, splat-map rasterisation, water surfaces
//! - [`buildings`]: building footprints, heights, roofs and placement
//! - [`imagery`]: orthophotos and seasonal Sentinel-2 composites at local metres (spec §14 Phase 8 T3)
//! - [`calibrate`]: region calibration – palettes, roof colours, seasonal tints (Phase 8 T3)
//! - [`forest`]: forest type and tree cover density (Copernicus HRL) per cell (Phase 8 T3)
//! - [`osm`]: OSM data in memory, PBF reading, OSM XML for fixtures
//! - [`diff`]: which stable edge IDs survive a rebuild (route re-matching)
//! - [`osm_changes`]: the OSM changes between two builds, from change files or two extracts (spec 4.7.4 S-3d)
//! - [`incremental`]: the dirty-tile rule of the incremental world build (spec 4.7.4 S-3d)
//! - [`filter`]: rideable ways and road classes
//! - [`projection`]: local metric projection
//! - [`build`]: ways → road graph with stable edge IDs, cleanup, dead ends
//! - [`dem`]: elevation sources (SRTM tiles, DTM grid layers, feathering)
//! - [`dtm`]: high-resolution DTM grids (GeoTIFF, XYZ, resampling)
//! - [`crs`]: UTM, Swiss LV95 and LAEA Europe projections of the DTM grids and land layers
//! - [`chains`]: through-roads across the OSM way splits
//! - [`profile`]: road elevation profiles (sampling, smoothing, limits)
//! - [`gradient_check`]: how far the built profiles flatten the climbs of the elevation data (realism plan P11)
//! - [`package`]: road-conformed terrain and 1 km tiles → world package
//! - [`par`]: parallel map with dynamic scheduling, results in order
//! - [`places`]: place names (OSM `place=*`) for the map labels (section `PLCE`)
//! - [`patch`]: world patches on the OSM sources (spec §14 Phase 16 16C; the format is `ocw_world::patch`)
//! - [`route`]: routes through the graph with their elevation
//! - [`svg`]: map of a road graph for visual checks
//! - [`bridges`]: bridge detection, planned decks and structures (spec §4.8.6)
//! - [`clean`]: world cleaning passes – polylines, near misses, junction mouths, vertical curves, terrain settling (spec §4.8)
//! - [`junctions`]: smooth junctions baked into the package – profiles reconciled with the junction surfaces, kinks across junctions, terrain samples, sections `JNCT` / `RDGE`, the `junction.seam` lint (spec §4.8.8 J2)
//! - [`lint`]: world lint – what looks physically wrong in a package (spec §4.8)
//! - [`spatial`]: bucket index over road segments
//! - [`stages`]: stage profile of a world build (time, CPU, peak memory)
//! - [`water`]: river and lake levels (spec §4.8)
//! - [`water_under_roads`]: no water on a road: levels lowered, streams cut (spec 4.8.6)
//! - [`traffic`]: traffic rules, signals, bus lines, car parks and aerodromes (sections `TRFC`, `AERO`; spec 14 Phase 18)

pub mod admin_areas;
pub mod areas;
pub mod bridges;
pub mod build;
pub mod buildings;
pub mod buildings_over;
pub mod calibrate;
pub mod chains;
pub mod clean;
pub mod clearance;
pub mod corridor;
pub mod crs;
pub mod dem;
pub mod diff;
pub mod dress;
pub mod dtm;
pub mod far_sources;
pub mod filter;
pub mod findings;
pub mod forest;
pub mod golden;
pub mod gradient_check;
pub mod imagery;
pub mod inclines;
pub mod incremental;
pub mod junction_heights;
pub mod junctions;
pub mod landuse;
pub mod lint;
pub mod mini_roundabouts;
pub mod object_size;
pub mod obstacles;
pub mod osm;
pub mod osm_changes;
pub mod package;
pub mod par;
pub mod patch;
pub mod places;
pub mod plan_check;
pub mod plants;
pub mod profile;
pub mod profile_check;
pub mod projection;
pub mod road_blocks;
pub mod road_places;
pub mod route;
pub mod shore;
pub mod spatial;
pub mod stages;
pub mod steep_roads;
pub mod surface_plan;
pub mod surface_solve;
pub mod svg;
pub mod terrain_check;
pub mod terrain_smooth;
pub mod traffic;
pub mod traffic_counts;
pub mod tunnels;
pub mod underpass;
pub mod vegetation;
pub mod water;
pub mod water_under_roads;
pub mod zone_seam;
