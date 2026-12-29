//! World data: routes, the road graph and world packages (spec §4).
//!
//! Coordinates are local metres, right-handed: `x` east, `y` up, `z` south
//! (matches Bevy's convention, so the renderer can use them directly).
//! Riders move along a [`Track`]: a fixed [`Route`] or a free-ride
//! [`RidePath`] through the [`RoadNetwork`] (spec §5.2).
//! This crate must build for `wasm32-unknown-unknown` (spec §3.5).

pub mod aero;
pub mod area_index;
pub mod bench_kit;
pub mod bike_signs;
pub mod border;
pub mod bridge_clip;
pub mod bridge_measure;
pub mod bridges;
pub mod buildings;
pub mod cached_area;
pub mod closure_gates;
pub mod coverage;
pub mod flora;
pub mod forest;
pub mod formats;
pub mod geo;
pub mod gpx;
pub mod gpx_import;
pub mod gradient;
pub mod graph;
pub mod graph_route;
pub mod grid;
pub mod ground;
pub mod inspect;
pub mod junction;
pub mod lamps;
pub mod landmarks;
pub mod landuse;
pub mod leaves;
pub mod light;
pub mod lod;
pub mod look;
pub mod looks;
pub mod manifest;
pub mod matching;
pub mod network;
pub mod obstacles;
pub mod occupancy;
pub mod ortho;
pub mod package;
pub mod passages;
pub mod patch;
pub mod path;
pub mod photo;
pub mod photo_drone;
pub mod photo_share;
pub mod photo_wall;
pub mod places;
pub mod plan;
pub mod plantings;
pub mod recipe;
pub mod region;
pub mod ride_frame;
pub mod riding_line;
pub mod road_clear;
pub mod road_condition;
pub mod road_dress;
pub mod road_feel;
pub mod road_layers;
pub mod road_surface;
pub mod road_wear;
pub mod roof_skeleton;
mod route;
pub mod route_file;
pub mod route_fit;
pub mod summary;
pub mod surface;
pub mod surface_lod;
mod terrain;
pub mod terrain_shadow;
pub mod track;
pub mod track_trees;
pub mod traffic;
pub mod trees;
pub mod tunnels;
pub mod vegetation;
pub mod water_detail;
pub mod water_lines;
pub mod woods;
pub mod world_set;

pub use gradient::{AVERAGE_AHEAD_M, ElevationProfile, GradeBand, ProfileSpec, average_grade};
pub use graph_route::{
    GraphRoute, OffRoadRule, RouteBreak, RoutePlan, RouteStep, StoredTrunk, TrackPart, TrackPoint,
    TrackStep,
};
pub use lamps::RoadLit;
pub use manifest::{Manifest, PackageIdentity, SignedManifest, TrustStore};
pub use network::{Exit, Junction, RoadNetwork, TurnClass};
pub use package::{RoadStrip, Tile, TileKey, WorldPackage};
pub use path::{RidePath, RouteProgress, RouteState, Segment, TurnReason};
pub use road_condition::RoadCondition;
pub use road_dress::RoadDress;
pub use road_surface::RoadSurface;
pub use route::{Route, RouteError, RoutePoint};
pub use route_file::{ElevationGrid, RouteFile};
pub use surface::Surface;
pub use terrain::{RoadProximity, Terrain, TerrainParams};
pub use track::Track;
pub use world_set::{Frame, WorldSet};
