//! The light's own geometry (global illumination, stages GI1 and GI0): what
//! a ray of light meets in the world, without the render meshes.
//!
//! - [`columns`]: the **column map** – per cell the ground's height, the
//!   solid things on it (a building up to its roof, a bridge's deck, the
//!   void of a tunnel), a crown layer, and the colours as reflectances
//!   (linear light). Cells of 1 m in the blocks near the rider, of 8 m for
//!   whole tiles, in the same type. Not a voxel grid: a column is solid
//!   below its ground, and the few cells with more in them name a short
//!   chain of spans, so light comes in under a bridge from its sides.
//! - [`shapes`]: the things of one streamed tile the map is made of (the
//!   renderer's sources: terrain, land-use colours, road strips, houses on
//!   their sites, plants of the day, bridges, tunnels, water).
//! - [`raster`]: a tile's shapes and its neighbours' made into columns.
//! - [`map`]: the resident columns, near and far ([`map::LightMap`]).
//! - [`ray`]: a ray through the map: what it hits, how far away, the
//!   normal, the colour, and how much light the crowns on its way let
//!   through. The inner loop of the light grid (GI2).
//! - [`weather`]: wet ground and snow on the map's colours, as the shaders
//!   put them on – live, the map stays as built.
//! - [`trace`]: the reference: a path tracer over the map (many bounces, a
//!   fixed seed), what the light grid is tested against.
//! - [`grid`]: the **light grid** (GI2): probes around the rider in two or
//!   three levels, which of them to measure next, and what the graphics
//!   card gets ([`texels`]).
//! - [`probe`]: one probe measured: its rays, and the grid's light read
//!   back for the further bounces.
//! - [`places`]: the test places' maps and the reference table.
//!
//! Positions in the map are metres from its [`map::LightMap::origin`] (east,
//! up, south; heights absolute). Light is in the renderer's units: a
//! radiance; the light falling on a surface is given as what a white,
//! matt surface there would shine (irradiance / π), the unit of the flat
//! ambient light (600 by day). Pure: no threads, clocks or files (spec
//! 3.5), the same numbers on every platform.

pub mod columns;
pub mod grid;
pub mod map;
pub mod places;
pub mod probe;
pub mod raster;
pub mod ray;
pub mod shapes;
pub mod texels;
pub mod trace;
pub mod weather;

pub use columns::{Columns, GroundKind, Solid, SolidKind};
pub use grid::{GridSpec, LightGrid};
pub use map::LightMap;
pub use ray::{Crowns, Hit, HitKind, Seen};
pub use shapes::{LightLook, TileShapes};
pub use trace::{KeyLight, Sky};
pub use weather::SurfaceWeather;

#[cfg(test)]
mod tests;
