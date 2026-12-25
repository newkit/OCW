//! What the walls beside the roads are built of (spec 4.8.3 *What the walls
//! are built of*, realism plan TX13): the retaining walls of a road's edge,
//! the walls of the openings under roads and the free walls of the map. The
//! world package says where they stand, not their material; the region
//! decides, and beside a bridge its abutment. The renderer's meshes
//! (`ocw_render::road_walls`, `obstacles`) and the light geometry
//! ([`crate::light`]) both ask here.

use super::bridge_look::{self, BEAM, EDGE, Finish, STRUCTURE};
use super::colour::lin3;
use super::house_style::{Layer, STYLES};
use super::surfaces::bridge_colour;
use crate::bridges::{Bridge, BridgeMaterial, BridgePart, BridgePiece};
use crate::package::{TileKey, WorldPackage};

/// Which wall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stand {
    /// It holds a road or the ground beside one.
    Road,
    /// It stands free (the map's `barrier=wall`).
    Free,
}

/// A wall's surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WallLook {
    pub layer: Layer,
    /// Its mean colour (linear), as seen from afar.
    pub colour: [f32; 3],
    /// Dressed slabs lie on top of it (walls laid in mortar); a dry stone
    /// wall has none, concrete is streaked down from its top.
    pub coping: bool,
}

/// The material code of a surface drawn like a bridge's
/// ([`bridge_look::code`]); `flags`: [`BEAM`], [`EDGE`].
pub fn surface_code(finish: Finish, flags: u16) -> u16 {
    17 * finish.number() + STRUCTURE + flags
}

impl WallLook {
    /// Its material code; the second number is the distance from its top
    /// (cm).
    pub fn code(&self) -> u16 {
        let edge = match self.layer {
            Layer::Concrete => EDGE,
            _ if self.coping => EDGE | BEAM,
            _ => 0,
        };
        surface_code(Finish::Layer(self.layer), edge)
    }
}

/// The concrete of retaining walls and abutments.
fn concrete() -> WallLook {
    let [r, g, b, _] = bridge_colour(BridgeMaterial::Concrete, BridgePart::Abutment);
    WallLook {
        layer: Layer::Concrete,
        colour: [r, g, b],
        coping: false,
    }
}

/// The deck over an opening: its face, streaked up from the lower edge, and
/// its underside.
pub fn deck() -> WallLook {
    let [r, g, b, _] = bridge_colour(BridgeMaterial::Concrete, BridgePart::Deck);
    WallLook {
        colour: [r, g, b],
        ..concrete()
    }
}

/// The walls of a region (its building style's id,
/// `assets/building-styles.toml`).
pub fn of_region(style: &str, stand: Stand) -> WallLook {
    let stone = |r, g, b| WallLook {
        layer: Layer::Stone,
        colour: lin3(r, g, b),
        coping: true,
    };
    match (style, stand) {
        // Andorra builds its road walls of the valley's granite and slate.
        ("pyrenean", _) => stone(0.50, 0.47, 0.42),
        // Tenerife: basalt, on the terraces and beside the roads.
        ("canary", _) => WallLook {
            layer: Layer::Basalt,
            colour: lin3(0.36, 0.33, 0.295),
            coping: false,
        },
        // The Black Forest's road walls: granite and red sandstone.
        ("blackforest", _) => stone(0.56, 0.49, 0.43),
        // Elsewhere a road is held by concrete; a free wall is of stone.
        (_, Stand::Road) => concrete(),
        (_, Stand::Free) => stone(0.55, 0.52, 0.47),
    }
}

/// A wall this near to a bridge's end, across the ground beyond its deck's
/// edge, belongs to its abutment (m) …
pub const AT_BRIDGE_M: f32 = 10.0;
/// … unless it stands this much higher or lower than the deck.
const AT_DECK_M: f32 = 12.0;

/// The walls' looks in one tile.
pub struct WallLooks<'a> {
    style: &'static str,
    bridges: Vec<&'a Bridge>,
}

impl<'a> WallLooks<'a> {
    /// In tile `key` of `pkg` with the bridges around it.
    pub fn of_tile(pkg: &WorldPackage, key: TileKey, bridges: &[&'a Bridge]) -> Self {
        let size = f64::from(pkg.tile_size_m);
        let o = key.origin(size);
        let ll = pkg
            .projection()
            .unproject([o[0] + size / 2.0, o[1] + size / 2.0]);
        // (By the place alone: no wall changes at a height above the sea.)
        let i = STYLES.select(pkg.time_zone.as_deref(), ll, f64::INFINITY);
        Self::new(&STYLES.styles[i].id, bridges)
    }

    pub fn new(style: &'static str, bridges: &[&'a Bridge]) -> Self {
        Self {
            style,
            bridges: bridges.to_vec(),
        }
    }

    /// The look of the wall around `p` (its middle).
    pub fn at(&self, p: [f32; 3], stand: Stand) -> WallLook {
        if stand == Stand::Road
            && let Some(b) = self.bridges.iter().find(|b| ends_at(b, p))
        {
            return beside(b);
        }
        of_region(self.style, stand)
    }
}

/// Whether the wall at `p` stands at an end of `b`.
fn ends_at(b: &Bridge, p: [f32; 3]) -> bool {
    [b.points.first(), b.points.last()]
        .into_iter()
        .flatten()
        .any(|e| {
            (e[0] - p[0]).hypot(e[2] - p[2]) < b.width_m / 2.0 + AT_BRIDGE_M
                && (e[1] - p[1]).abs() < AT_DECK_M
        })
}

/// The wall beside the abutment of `b`: the same material and colour.
fn beside(b: &Bridge) -> WallLook {
    let m = bridge_look::drawn_material(b, bridge_look::STONE_ON_SMALL_BRIDGES);
    let piece = BridgePiece::Abutment;
    match bridge_look::finish(piece, m) {
        Finish::Layer(Layer::Stone) => WallLook {
            layer: Layer::Stone,
            colour: bridge_look::colour(piece, m, [0.0; 3]),
            coping: true,
        },
        _ => concrete(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridges::{BridgeStructure, Railing, tests::bridge};

    #[test]
    fn every_region_has_its_walls() {
        let at = |s, w| of_region(s, w).layer;
        for w in [Stand::Road, Stand::Free] {
            assert_eq!(at("pyrenean", w), Layer::Stone);
            assert_eq!(at("canary", w), Layer::Basalt);
            assert_eq!(at("blackforest", w), Layer::Stone);
        }
        for s in ["central", "alpine"] {
            assert_eq!(at(s, Stand::Road), Layer::Concrete);
            assert_eq!(at(s, Stand::Free), Layer::Stone);
        }
        for s in &STYLES.styles {
            for w in [Stand::Road, Stand::Free] {
                let l = of_region(&s.id, w);
                // Whole codes and colours that pack.
                assert!((STRUCTURE..2048).contains(&l.code()), "{}", s.id);
                assert_eq!(l.code() % 16, l.layer as u16);
                assert_eq!(l.code() / 16 % 16, l.layer as u16);
                assert!(l.colour.iter().all(|c| (0.02..0.6).contains(c)));
                // Mortar has a coping, a dry wall none.
                assert_eq!(l.coping, l.layer == Layer::Stone);
            }
        }
        assert!(deck().code() & EDGE != 0 && deck().code() & BEAM == 0);
    }

    /// A bridge's abutment and the wall beside it take the same stone; the
    /// walls further off and the free ones are the region's.
    #[test]
    fn beside_a_bridge_the_wall_is_its_abutments() {
        let mut b = bridge(BridgeStructure::Beam, Railing::Parapet);
        b.material = BridgeMaterial::Stone;
        let end = *b.points.last().unwrap();
        let by = |dx: f32, dy: f32| [end[0] + dx, end[1] + dy, end[2]];
        let near = [&b];
        let looks = WallLooks::new("central", &near);
        let l = looks.at(by(4.0, -2.0), Stand::Road);
        assert_eq!(l.layer, Layer::Stone);
        assert_eq!(
            l.colour,
            bridge_look::colour(BridgePiece::Abutment, BridgeMaterial::Stone, [0.0; 3])
        );
        assert_eq!(looks.at(by(40.0, 0.0), Stand::Road).layer, Layer::Concrete);
        assert_eq!(looks.at(by(4.0, -30.0), Stand::Road).layer, Layer::Concrete);
        let free = looks.at(by(4.0, 0.0), Stand::Free);
        assert_eq!(free, of_region("central", Stand::Free));
        // … and a concrete bridge's are concrete where walls are of stone.
        b.material = BridgeMaterial::Concrete;
        let near = [&b];
        let looks = WallLooks::new("pyrenean", &near);
        assert_eq!(looks.at(by(4.0, -2.0), Stand::Road), concrete());
        assert_eq!(looks.at(by(40.0, 0.0), Stand::Road).layer, Layer::Stone);
    }
}
