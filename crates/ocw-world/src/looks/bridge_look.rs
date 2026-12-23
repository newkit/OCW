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
/// On stone: a parapet, whose set-off edge is its coping.
pub const BEAM: u16 = 512;
/// … and on a piece with a set-off edge: the second number is the distance
/// from it in centimetres ([`edge_cm`]). A concrete deck's lower edge is
/// darker and streaked, an arch's ring and a parapet's coping are dressed
/// stone.
pub const EDGE: u16 = 1024;

/// A vertex's material code (exact in a 16-bit float, below 2048).
pub fn code(piece: BridgePiece, finish: Finish) -> u16 {
    let n = finish.number();
    let beam = finish == Finish::Layer(Layer::Timber) && is_member(piece)
        || finish == Finish::Layer(Layer::Stone) && piece == BridgePiece::Parapet;
    let flag = |on: bool, f: u16| if on { f } else { 0 };
    n + 16 * n + STRUCTURE + flag(beam, BEAM) + flag(has_edge(piece, finish), EDGE)
}

/// Whether an edge of `piece` is set off from the rest of it.
fn has_edge(piece: BridgePiece, finish: Finish) -> bool {
    use BridgePiece::{ArchWall, DeckEnd, DeckSide, Parapet};
    match finish {
        Finish::Layer(Layer::Concrete) => matches!(piece, DeckSide | DeckEnd),
        Finish::Layer(Layer::Stone) => matches!(piece, ArchWall | Parapet),
        _ => false,
    }
}

/// Vertex `i`'s distance from its piece's set-off edge in whole
/// centimetres (at most 20 m, exact in a 16-bit float), 0 without one.
pub fn edge_cm(m: &BridgeMesh, i: usize, finish: Finish) -> f32 {
    if has_edge(m.pieces[i], finish) {
        (m.edges[i] * 100.0).round().clamp(0.0, 2000.0)
    } else {
        0.0
    }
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
        return Finish::Layer(Layer::RoofShingles);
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

/// A concrete parapet is a little lighter than the deck, and greyer: this
/// share of its colour is grey.
pub const PARAPET_TONE: f32 = 1.12;
pub const PARAPET_GREY: f32 = 0.7;

/// A concrete parapet's colour beside a deck of `deck`.
fn parapet_colour(deck: [f32; 3]) -> [f32; 3] {
    let grey = 0.2126 * deck[0] + 0.7152 * deck[1] + 0.0722 * deck[2];
    deck.map(|x| (x + (grey - x) * PARAPET_GREY) * PARAPET_TONE)
}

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
        // concrete is cast later than the deck and keeps apart from it.
        Finish::Layer(l) if piece == BridgePiece::Parapet => {
            let deck = c(material, BridgePart::Deck);
            if l == Layer::Concrete {
                parapet_colour(deck)
            } else {
                deck
            }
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
    use crate::bridges::{Arch, DECK_TOP_BELOW_M, PARAPET_H_M, bridge_mesh, tests::bridge};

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
                                Layer::Concrete
                                    | Layer::Stone
                                    | Layer::Timber
                                    | Layer::RoofShingles
                            )
                    ),
                    "{p:?} of {m:?}: {f:?}"
                );
                assert_eq!(
                    f == Finish::Layer(Layer::RoofShingles),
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
        assert!(!beam(BridgePiece::Boards, Wood));
        let member = |p, m| code(p, finish(p, m)) & BEAM != 0;
        assert!(!member(BridgePiece::Truss, Steel) && !member(BridgePiece::DeckSide, Concrete));
    }

    #[test]
    fn a_concrete_parapet_is_concrete_and_its_rails_are_steel() {
        let c = |p| colour(p, BridgeMaterial::Concrete, [0.0; 3]);
        let (parapet, deck) = (c(BridgePiece::Parapet), c(BridgePiece::DeckSide));
        // Lighter and greyer, and it packs.
        let warm = |c: [f32; 3]| c[0] / c[2];
        assert!(parapet[1] > 1.1 * deck[1] && warm(parapet) < warm(deck) - 0.05);
        assert!(parapet.iter().all(|x| *x < 1.0));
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

    /// A concrete deck's lower edge, an arch's line and a parapet's top are
    /// at 0; the distances grow away from them and stay in the format.
    #[test]
    fn edges_are_measured_from_the_right_line() {
        for material in [BridgeMaterial::Concrete, BridgeMaterial::Stone] {
            let mut b = bridge(BridgeStructure::Arch, Railing::Parapet);
            b.material = material;
            let (len, deck) = (b.length_m(), b.points[0][1]);
            b.arches = vec![Arch {
                from_m: 0.5,
                to_m: len - 0.5,
                spring_y: deck - 8.0,
                crown_y: deck - 2.0,
            }];
            let m = bridge_mesh(&b);
            assert_eq!(m.edges.len(), m.positions.len());
            let (mut rings, mut copings) = ([0, 0], [0, 0]);
            for i in 0..m.positions.len() {
                let (p, piece) = (m.positions[i], m.pieces[i]);
                let f = finish(piece, material);
                let cm = edge_cm(&m, i, f);
                assert!(cm.fract() == 0.0 && (0.0..=2000.0).contains(&cm));
                if code(piece, f) & EDGE == 0 {
                    assert_eq!(cm, 0.0);
                    continue;
                }
                let deck = b.deck_near(p[0], p[2]).unwrap().1;
                match piece {
                    BridgePiece::DeckSide | BridgePiece::DeckEnd => {
                        let up = p[1] - (deck - DECK_TOP_BELOW_M - b.deck_m);
                        assert!((cm / 100.0 - up).abs() < 0.02, "{cm} at {up}");
                    }
                    BridgePiece::Parapet => {
                        let down = deck - DECK_TOP_BELOW_M + PARAPET_H_M - p[1];
                        assert!((cm / 100.0 - down).abs() < 0.02, "{cm} at {down}");
                        copings[usize::from(cm > 0.0)] += 1;
                    }
                    BridgePiece::ArchWall => {
                        let up = deck - DECK_TOP_BELOW_M - b.deck_m - p[1];
                        // On the arch or at the deck's bottom edge.
                        if up > 0.02 {
                            assert_eq!(cm, 0.0);
                        }
                        rings[usize::from(cm > 0.0)] += 1;
                    }
                    p => panic!("{p:?} has no edge"),
                }
            }
            if material == BridgeMaterial::Stone {
                assert!(rings[0] > 0 && rings[1] > 0, "{rings:?}");
                assert!(copings[0] > 0 && copings[1] > 0, "{copings:?}");
            }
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
