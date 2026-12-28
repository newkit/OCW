//! The plain colours of the roads, the bridges and the tunnels (linear).

use crate::bridges::{BridgeMaterial, BridgePart};
use crate::graph::RoadClass;
use crate::road_surface::RoadSurface;

/// The concrete of a tunnel's vault before the soot darkens it.
pub const TUNNEL_CONCRETE: f32 = 0.47;
/// The light band painted on the lower tunnel walls, at the foot (it gets
/// up to 0.08 lighter towards its top).
pub const TUNNEL_BAND: f32 = 0.70;

/// The concrete of a gallery's roof and pillars and of a box tunnel.
pub const GALLERY_CONCRETE: f32 = 0.76;
/// Still water from above (linear).
pub fn water_colour() -> [f32; 4] {
    lin(0.16, 0.30, 0.37)
}

fn lin(r: f32, g: f32, b: f32) -> [f32; 4] {
    let c = super::colour::lin3(r, g, b);
    [c[0], c[1], c[2], 1.0]
}

/// A road in use (`assets/materials.toml`, `asphalt`): fresh asphalt sends
/// back 4 - 5 % of the light, an old one 10 - 15 %.
pub const ASPHALT: [f32; 4] = [0.0790, 0.0800, 0.0790, 1.0];

/// Flat colour of a road (linear): by category where the surface is the
/// category's default (as before the material library), else by surface.
pub fn road_colour(class: RoadClass, surface: RoadSurface) -> [f32; 4] {
    if surface == RoadSurface::of_class(class) {
        return match class {
            RoadClass::Track => lin(0.55, 0.47, 0.36),
            RoadClass::Path => lin(0.62, 0.56, 0.45),
            _ => ASPHALT,
        };
    }
    match surface {
        RoadSurface::Asphalt => ASPHALT,
        // As its picture.
        RoadSurface::WornAsphalt => [0.0929, 0.0915, 0.0815, 1.0],
        RoadSurface::Gravel => lin(0.58, 0.53, 0.45),
        RoadSurface::Paving => lin(0.45, 0.42, 0.38),
        RoadSurface::Dirt => lin(0.5, 0.41, 0.31),
    }
}

/// Plain colour (linear RGBA) of a bridge part of a material: the hook for
/// the material library.
pub fn bridge_colour(material: BridgeMaterial, part: BridgePart) -> [f32; 4] {
    let base = match material {
        BridgeMaterial::Concrete => (0.66, 0.65, 0.62),
        BridgeMaterial::Stone => (0.58, 0.54, 0.47),
        BridgeMaterial::Steel => (0.36, 0.40, 0.43),
        BridgeMaterial::Wood => (0.47, 0.33, 0.21),
    };
    let (r, g, b) = match part {
        // Railings of concrete bridges are steel; the rest is the material.
        BridgePart::Railing if material == BridgeMaterial::Concrete => (0.55, 0.57, 0.58),
        BridgePart::Frame if material == BridgeMaterial::Concrete => (0.36, 0.40, 0.43),
        BridgePart::Roof => (0.40, 0.26, 0.18),
        // Supports a little darker (weathered, damp).
        BridgePart::Pier | BridgePart::Abutment => (base.0 * 0.88, base.1 * 0.88, base.2 * 0.88),
        BridgePart::Arch => (base.0 * 0.92, base.1 * 0.92, base.2 * 0.92),
        _ => base,
    };
    lin(r, g, b)
}
