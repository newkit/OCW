//! What each piece of a bridge is drawn as (spec 4.8.6 *Materials*): the
//! library's concrete, stone, timber and shingles, or plain painted or
//! galvanised steel; its colour, how its texture lies on it and whether
//! rain and snow reach it. The renderer's meshes and the light geometry
//! ([`crate::light`]) both ask here.

use super::house_style::Layer;
use super::surfaces::bridge_colour;
use crate::bridges::{
    Bridge, BridgeMaterial, BridgeMesh, BridgePart, BridgePiece, BridgeStructure, Railing,
};

/// The surface of a piece.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Finish {
    /// A layer of the library's building textures.
    Layer(Layer),
    /// Painted steel: shader values, no picture.
    Painted,
    /// Galvanised steel (rails, posts, cables): shader values, no picture.
    Galvanised,
}

impl Finish {
    /// The steels' numbers beside the building layers (`structure.wesl`).
    pub const PAINTED: u16 = 14;
    pub const GALVANISED: u16 = 13;

    pub fn number(self) -> u16 {
        match self {
            Self::Layer(l) => l as u16,
            Self::Painted => Self::PAINTED,
            Self::Galvanised => Self::GALVANISED,
        }
    }
}

/// Added to a vertex's material code (lower + 16 × upper layer) on a
/// bridge: the shader breaks up its texture's repetition and takes the
/// colour's alpha as the share of rain and snow that reaches it.
pub const STRUCTURE: u16 = 256;
/// … and on a timber member, which is one piece of wood and no boarding.
pub const BEAM: u16 = 512;

/// A vertex's material code (exact in a 16-bit float, below 2048).
pub fn code(piece: BridgePiece, finish: Finish) -> u16 {
    let n = finish.number();
    let beam = finish == Finish::Layer(Layer::Timber) && is_member(piece);
    n + 16 * n + STRUCTURE + if beam { BEAM } else { 0 }
}

fn is_member(piece: BridgePiece) -> bool {
    use BridgePiece::{CoveredPost, Post, Rail, Tower, Truss};
    matches!(piece, Rail | Post | CoveredPost | Truss | Tower)
}

/// What `piece` is drawn as on a bridge of `material`. Never the library's
/// metal: that is ribbed sheeting for barns.
pub fn finish(piece: BridgePiece, material: BridgeMaterial) -> Finish {
    // The roof of a covered bridge: wooden shingles.
    if piece == BridgePiece::Roof {
        return Finish::Layer(Layer::RoofSlates);
    }
    match piece.material(material) {
        BridgeMaterial::Concrete => Finish::Layer(Layer::Concrete),
        BridgeMaterial::Stone => Finish::Layer(Layer::Stone),
        BridgeMaterial::Wood => Finish::Layer(Layer::Timber),
        BridgeMaterial::Steel => match piece {
            BridgePiece::Rail | BridgePiece::Post | BridgePiece::Cable => Finish::Galvanised,
            _ => Finish::Painted,
        },
    }
}

/// The paints of steel bridges (sRGB): grey-green, dark green, blue-grey,
/// light grey.
pub const PAINTS: [[f32; 3]; 4] = [
    [0.42, 0.49, 0.44],
    [0.24, 0.35, 0.29],
    [0.36, 0.40, 0.43],
    [0.58, 0.61, 0.61],
];

/// The paint (linear) of the steel bridge with `seed` ([`paint_seed`]).
pub fn paint(seed: u64) -> [f32; 3] {
    let h = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32;
    let [r, g, b] = PAINTS[(h % PAINTS.len() as u64) as usize];
    super::colour::lin3(r, g, b)
}

/// A concrete parapet's tone beside the deck's.
pub const PARAPET_TONE: f32 = 1.18;

/// The colour (linear) of a piece: its material's, where a texture is drawn
/// its mean; painted steel takes `paint`.
pub fn colour(piece: BridgePiece, material: BridgeMaterial, paint: [f32; 3]) -> [f32; 3] {
    let c = |m, part| {
        let [r, g, b, _] = bridge_colour(m, part);
        [r, g, b]
    };
    match finish(piece, material) {
        Finish::Painted => paint,
        // As the railings of a concrete bridge always were.
        Finish::Galvanised => c(BridgeMaterial::Concrete, BridgePart::Railing),
        // A solid parapet is the bridge's own, not its railing's; one of
        // concrete is cast later than the deck and stays lighter.
        Finish::Layer(l) if piece == BridgePiece::Parapet => {
            let lighter = if l == Layer::Concrete { PARAPET_TONE } else { 1.0 };
            c(material, BridgePart::Deck).map(|x| x * lighter)
        }
        Finish::Layer(_) => c(piece.material(material), piece.part()),
    }
}

/// The seed of a bridge's paint: the same for all the pieces the map split
/// one bridge into and for the decks beside each other (`near`: the bridges
/// around it) – the smallest of their ways.
pub fn paint_seed(b: &Bridge, near: &[&Bridge]) -> u64 {
    let id = |b: &Bridge| b.osm_way as u64;
    let steel: Vec<&Bridge> = near
        .iter()
        .copied()
        .filter(|n| n.material == BridgeMaterial::Steel && n.points.len() > 1)
        .collect();
    let mut seen = vec![false; steel.len()];
    let mut open = vec![b];
    let mut seed = id(b);
    while let Some(at) = open.pop() {
        for (i, n) in steel.iter().enumerate() {
            if !seen[i] && touch(at, n) {
                seen[i] = true;
                seed = seed.min(id(n));
                open.push(n);
            }
        }
    }
    seed
}

/// Whether two decks meet or lie side by side: an end of one is beside the
/// other, at its height.
fn touch(a: &Bridge, b: &Bridge) -> bool {
    let beside = |a: &Bridge, b: &Bridge| {
        let reach = (a.width_m + b.width_m) / 2.0 + 3.0;
        [a.points.first(), a.points.last()]
            .into_iter()
            .flatten()
            .any(|p| {
                b.deck_near(p[0], p[2])
                    .is_some_and(|(d, y)| d < reach && (y - p[1]).abs() < 1.5)
            })
    };
    a.points.len() > 1 && b.points.len() > 1 && (beside(a, b) || beside(b, a))
}

/// Whether small bridges of concrete on small roads get stone sides where
/// the map names no material (open question Q-TX4a; its proposal is `true`).
/// This is the one switch: the meshes and the light geometry ask
/// [`drawn_material`].
pub const STONE_ON_SMALL_BRIDGES: bool = false;
/// … up to this length and carriageway width (m).
pub const SMALL_BRIDGE_M: f32 = 25.0;
pub const SMALL_ROAD_M: f32 = 6.0;

/// The material `b` is drawn in: the package's, with `stone_on_small`
/// ([`STONE_ON_SMALL_BRIDGES`]) stone for small concrete beam bridges with
/// solid parapets on small roads; the shape stays. (The package does not
/// say whether the map named the concrete.)
pub fn drawn_material(b: &Bridge, stone_on_small: bool) -> BridgeMaterial {
    let small = b.material == BridgeMaterial::Concrete
        && b.structure == BridgeStructure::Beam
        && b.railing == Railing::Parapet
        && b.width_m <= SMALL_ROAD_M
        && b.length_m() <= SMALL_BRIDGE_M;
    if stone_on_small && small {
        BridgeMaterial::Stone
    } else {
        b.material
    }
}

/// The concrete's formwork joints lie every 1.36 m, the first 0.57 m up; a
/// deck's side and a parapet start this far up the picture, so that no
/// joint runs along them.
pub const CONCRETE_FOOT_M: f32 = 0.6;

/// The texture coordinates of vertex `i` of `m` as `finish` is drawn: a
/// covered bridge's boards stand upright, a timber deck's planks lie
/// across, a concrete band keeps clear of the picture's level joints.
pub fn place(m: &BridgeMesh, i: usize, finish: Finish) -> [f32; 2] {
    let [u, v] = m.uvs[i];
    match (m.pieces[i], finish) {
        (BridgePiece::Boards | BridgePiece::DeckTop, Finish::Layer(Layer::Timber)) => [v, u],
        (
            BridgePiece::DeckSide | BridgePiece::DeckEnd | BridgePiece::Parapet,
            Finish::Layer(Layer::Concrete),
        ) => [u, v + CONCRETE_FOOT_M],
        _ => [u, v],
    }
}

/// The share of rain and snow (0 or 1) that reaches vertex `i` of `m`, the
/// mesh of `b`: none on faces looking down and on what stands under a
/// covered bridge's roof.
pub fn exposure(b: &Bridge, m: &BridgeMesh, i: usize) -> f32 {
    let (p, n) = (m.positions[i], m.normals[i]);
    if n[1] < -0.3 {
        return 0.0;
    }
    let under_roof = b.structure == BridgeStructure::Covered
        && match m.pieces[i] {
            BridgePiece::DeckTop | BridgePiece::CoveredPost => true,
            // The board walls: their outer faces only.
            BridgePiece::Boards => {
                let d = |q: [f32; 3]| b.deck_near(q[0], q[2]).map_or(0.0, |(d, _)| d);
                n[1] > 0.3 || d([p[0] + 0.1 * n[0], p[1], p[2] + 0.1 * n[2]]) < d(p)
            }
            _ => false,
        };
    if under_roof { 0.0 } else { 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridges::{bridge_mesh, tests::bridge};

    /// Every piece of every material has a surface of the plan: never the
    /// ribbed metal sheet, never glass, plaster or brick; steel without a
    /// picture; members, sides and supports of what they are built of.
    #[test]
    fn every_piece_has_its_material() {
        use BridgeMaterial::{Concrete, Steel, Stone, Wood};
        for &m in BridgeMaterial::ALL {
            for &p in BridgePiece::ALL {
                let f = finish(p, m);
                assert!(
                    matches!(
                        f,
                        Finish::Painted
                            | Finish::Galvanised
                            | Finish::Layer(
                                Layer::Concrete | Layer::Stone | Layer::Timber | Layer::RoofSlates
                            )
                    ),
                    "{p:?} of {m:?}: {f:?}"
                );
                assert_eq!(
                    f == Finish::Layer(Layer::RoofSlates),
                    p == BridgePiece::Roof
                );
                // Whole codes that pack into 16-bit floats.
                let c = code(p, f);
                assert!((STRUCTURE..2048).contains(&c));
                assert_eq!((c % 16, c / 16 % 16), (f.number(), f.number()));
            }
        }
        let layer = Finish::Layer;
        let f = finish;
        assert_eq!(f(BridgePiece::Parapet, Concrete), layer(Layer::Concrete));
        assert_eq!(f(BridgePiece::Rail, Concrete), Finish::Galvanised);
        assert_eq!(f(BridgePiece::Parapet, Stone), layer(Layer::Stone));
        assert_eq!(f(BridgePiece::ArchUnderside, Stone), layer(Layer::Stone));
        assert_eq!(f(BridgePiece::Truss, Steel), Finish::Painted);
        assert_eq!(f(BridgePiece::Cable, Steel), Finish::Galvanised);
        assert_eq!(f(BridgePiece::DeckSide, Steel), Finish::Painted);
        assert_eq!(f(BridgePiece::Boards, Wood), layer(Layer::Timber));
        // A pier is a block of 1.4 m, an abutment stands in the ground.
        for m in [Steel, Wood] {
            assert_eq!(f(BridgePiece::Abutment, m), layer(Layer::Concrete));
            assert_eq!(f(BridgePiece::Pier, m), layer(Layer::Concrete));
        }
        let beam = |p, m| code(p, finish(p, m)) >= BEAM;
        assert!(beam(BridgePiece::Rail, Wood) && beam(BridgePiece::CoveredPost, Wood));
        assert!(!beam(BridgePiece::Boards, Wood) && !beam(BridgePiece::Truss, Steel));
    }

    #[test]
    fn a_concrete_parapet_is_concrete_and_its_rails_are_steel() {
        let c = |p| colour(p, BridgeMaterial::Concrete, [0.0; 3]);
        let (parapet, deck) = (c(BridgePiece::Parapet), c(BridgePiece::DeckSide));
        for i in 0..3 {
            assert!((parapet[i] / deck[i] - PARAPET_TONE).abs() < 1e-3);
            assert!(parapet[i] < 1.0, "it packs");
        }
        assert_ne!(c(BridgePiece::Rail), c(BridgePiece::Parapet));
        // Only painted steel takes the paint.
        let red = [1.0, 0.0, 0.0];
        for &m in BridgeMaterial::ALL {
            for &p in BridgePiece::ALL {
                assert_eq!(
                    colour(p, m, red) == red,
                    finish(p, m) == Finish::Painted,
                    "{p:?} of {m:?}"
                );
            }
        }
    }

    #[test]
    fn one_steel_bridge_has_one_paint() {
        let part = |way: i64, x: f32, z: f32| {
            let mut b = bridge(BridgeStructure::Truss, Railing::Rail);
            b.material = BridgeMaterial::Steel;
            b.osm_way = way;
            for p in &mut b.points {
                *p = [p[0] + x, p[1] + x / 40.0, p[2] + z];
            }
            b
        };
        // Three ways in a row, a deck beside them, another bridge far off.
        let row = [part(9, 0.0, 0.0), part(4, 40.0, 0.0), part(7, 80.0, 0.0)];
        let beside = part(12, 0.0, 7.0);
        let far = part(1, 0.0, 60.0);
        let near = [&row[0], &row[1], &row[2], &beside, &far];
        for b in row.iter().chain([&beside]) {
            assert_eq!(paint_seed(b, &near), 4);
        }
        assert_eq!(paint_seed(&far, &near), 1);
        // The paints are all used.
        let used: std::collections::BTreeSet<[u32; 3]> =
            (0..40).map(|s| paint(s).map(f32::to_bits)).collect();
        assert_eq!(used.len(), PAINTS.len());
    }

    /// The open question's switch: off, nothing is guessed; on, only small
    /// concrete beam bridges with parapets on small roads.
    #[test]
    fn stone_on_small_bridges_is_one_switch() {
        let mut b = bridge(BridgeStructure::Beam, Railing::Parapet);
        b.material = BridgeMaterial::Concrete;
        assert_eq!(drawn_material(&b, true), BridgeMaterial::Concrete, "40 m");
        b.points.truncate(5);
        assert_eq!(drawn_material(&b, false), BridgeMaterial::Concrete);
        assert_eq!(drawn_material(&b, true), BridgeMaterial::Stone, "20 m");
        b.width_m = 8.0;
        assert_eq!(drawn_material(&b, true), BridgeMaterial::Concrete);
        b.width_m = 5.0;
        b.material = BridgeMaterial::Wood;
        assert_eq!(drawn_material(&b, true), BridgeMaterial::Wood);
    }

    #[test]
    fn undersides_and_covered_insides_stay_dry() {
        for &s in BridgeStructure::ALL {
            let mut b = bridge(s, Railing::Rail);
            b.material = BridgeMaterial::Wood;
            let m = bridge_mesh(&b);
            let (mut inner, mut outer) = (0, 0);
            for i in 0..m.positions.len() {
                let e = exposure(&b, &m, i);
                let (n, z) = (m.normals[i], m.positions[i][2]);
                match m.pieces[i] {
                    BridgePiece::Underside => assert_eq!(e, 0.0),
                    BridgePiece::DeckSide => assert_eq!(e, 1.0),
                    BridgePiece::Roof => assert_eq!(e, if n[1] > 0.0 { 1.0 } else { 0.0 }),
                    BridgePiece::Boards if n[2].abs() > 0.9 => {
                        let out = n[2] * z > 0.0;
                        assert_eq!(e, if out { 1.0 } else { 0.0 }, "{n:?} at {z}");
                        *(if out { &mut outer } else { &mut inner }) += 1;
                    }
                    BridgePiece::DeckTop => {
                        assert_eq!(e == 0.0, s == BridgeStructure::Covered);
                    }
                    _ => {}
                }
            }
            assert_eq!(inner > 0 && outer > 0, s == BridgeStructure::Covered);
        }
    }

    /// The boards of a covered bridge stand upright, a timber deck's planks
    /// lie across; one unit stays one metre.
    #[test]
    fn boards_stand_and_planks_lie_across() {
        let mut b = bridge(BridgeStructure::Covered, Railing::Rail);
        b.material = BridgeMaterial::Wood;
        let m = bridge_mesh(&b);
        for i in 0..m.positions.len() {
            let p = m.pieces[i];
            let at = place(&m, i, finish(p, b.material));
            let turned = matches!(p, BridgePiece::Boards | BridgePiece::DeckTop);
            let [u, v] = m.uvs[i];
            assert_eq!(at, if turned { [v, u] } else { [u, v] }, "{p:?}");
        }
    }
}
