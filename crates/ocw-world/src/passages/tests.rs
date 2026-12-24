use super::fixture::{AT, BEFORE, BEHIND, GAP_M, LOWER_Y, ROAD, Shape, UNDER, world};
use super::*;

const KEY: TileKey = TileKey { x: 0, z: 0 };

fn of(s: &Shape, which: Stretches) -> (LowerWays, Vec<Passage>) {
    let pkg = world(s);
    let g = pkg.graph.as_deref().unwrap();
    PassageIndex::new(g, 1000.0).of_tile(g, pkg.look.tunnels.as_ref(), which, KEY)
}

fn main_of(ps: &[Passage]) -> &Passage {
    ps.iter()
        .find(|p| p.axis.iter().any(|a| a.covered))
        .expect("a passage")
}

/// The short tagged tunnel at a skew under the primary: one passage with
/// the road over it, its approaches carried on into the street's other
/// edges.
#[test]
fn a_tagged_underpass_is_a_passage_with_its_approaches() {
    let (ways, ps) = of(&Shape::default(), Stretches::Open);
    let p = main_of(&ps);
    assert_eq!(p.edge, UNDER as u32);
    assert!(p.over.contains(&(ROAD as u32)), "{:?}", p.over);
    assert_eq!((p.half, p.headroom), (2.5, 4.5));
    // 8 m of road at 60°: 9.2 m, and the skew of the street's width.
    let covered = p.axis.iter().filter(|a| a.covered).count() as f64 * STEP_M;
    assert!((9.0..16.5).contains(&covered), "{covered}");
    let near: Vec<u32> = ps.iter().map(|p| p.edge).collect();
    assert!(near.contains(&(BEFORE as u32)) && near.contains(&(BEHIND as u32)));

    let up = LOWER_Y + GAP_M;
    let u = ways.under(AT, up).expect("the street under the road");
    assert_eq!(u.edge, UNDER as u32);
    assert!((u.gap - GAP_M).abs() < 1e-6 && u.lateral < 1e-6);
    assert!((u.deck_m() - DECK_M).abs() < 1e-9);
    // Beside the clear width there is nothing under it.
    let d = Shape::default().dir();
    let side = |l: f64| [AT[0] - d[1] * l, AT[1] + d[0] * l];
    assert!(ways.under(side(2.9), up).is_some());
    assert!(ways.under(side(3.1), up).is_none());
    // Nor under the street itself.
    assert!(ways.under(AT, LOWER_Y).is_none());
    assert_eq!(ways.over(AT, LOWER_Y, 0.0), Some(up));
}

/// The tags do not matter, the heights do: an untagged dip is a passage, a
/// road lying 1.5 m over another is none.
#[test]
fn the_heights_decide_not_the_tags() {
    let dip = Shape {
        tunnel: None,
        ..Shape::default()
    };
    assert_eq!(main_of(&of(&dip, Stretches::Open).1).edge, UNDER as u32);
    let lying = Shape { gap_m: 1.5, ..dip };
    let (ways, ps) = of(&lying, Stretches::Open);
    assert!(ps.is_empty(), "{ps:?}");
    assert!(ways.under(AT, LOWER_Y + 1.5).is_none());
}

/// Two arms of one narrow fork, the one dropping so steeply that it lies
/// 2.4 m under the other while their carriageways still overlap: a fault
/// of the heights, no passage.
#[test]
fn arms_of_one_fork_are_no_passage() {
    use crate::junction::fixtures::{Road, graph};
    let a = 6f64.to_radians();
    let v = [
        [500.0, 500.0],
        [400.0, 500.0],
        [600.0, 500.0],
        [500.0 + 100.0 * a.cos(), 500.0 + 100.0 * a.sin()],
    ];
    let g = graph(
        &v,
        vec![
            Road::straight(&v, 1, 0, RoadClass::Primary, 7.5, |_| 100.0),
            Road::straight(&v, 0, 2, RoadClass::Primary, 7.5, |_| 100.0),
            Road::straight(&v, 0, 3, RoadClass::Primary, 7.5, |s| 100.0 - s * 0.06),
        ],
    );
    let i = PassageIndex::new(&g, 1000.0);
    let all = i.of_tile(&g, None, Stretches::All, KEY).1;
    assert!(!all.is_empty() && all.iter().all(|p| p.fork), "{all:?}");
    assert!(i.of_tile(&g, None, Stretches::Open, KEY).1.is_empty());
    // The underpass beside the roundabout is none.
    assert!(!main_of(&of(&Shape::default(), Stretches::Open).1).fork);
}

/// The legs of a steep path's serpentine lie over each other at its turn
/// (Liechtenstein, way 297737088): no way passes under another there. A
/// long loop back over itself is a passage.
#[test]
fn the_legs_of_a_serpentine_are_no_passage() {
    use crate::junction::fixtures::{Road, graph};
    let of = |out: f64, climb: f64| {
        let v = [[500.0, 500.0], [500.6, 501.5]];
        let far = 500.0 + out;
        let path = Road {
            from: 0,
            to: 1,
            points: vec![v[0], [far, 500.0], [far, 501.5], v[1]],
            class: RoadClass::Path,
            width_m: 2.0,
            height: Box::new(move |s| 100.0 + climb * s),
        };
        let g = graph(&v, vec![path]);
        let i = PassageIndex::new(&g, 1000.0);
        i.of_tile(&g, None, Stretches::All, KEY).1
    };
    let turn = of(12.0, 0.15);
    assert!(!turn.is_empty() && turn.iter().all(|p| p.fork), "{turn:?}");
    let loops = of(60.0, 0.03);
    assert!(loops.iter().any(|p| !p.fork), "{loops:?}");
}

/// A tunnel through a hill keeps its own roof: no opening of the road's;
/// the check looks at it all the same.
#[test]
fn a_bored_tunnel_is_no_opening_but_is_checked() {
    let bored = Shape {
        tunnel: Some(SectionKind::Bored),
        hill_m: Some(2.0),
        ..Shape::default()
    };
    let (ways, ps) = of(&bored, Stretches::Open);
    assert!(ps.iter().all(|p| p.edge != UNDER as u32), "{ps:?}");
    assert!(ways.under(AT, LOWER_Y + GAP_M).is_none());
    assert_eq!(main_of(&of(&bored, Stretches::All).1).edge, UNDER as u32);
}

/// A low passage keeps its headroom as long as it can: the deck gets
/// thinner first.
#[test]
fn a_low_passage_has_a_thinner_deck() {
    assert_eq!(deck_m(6.0, 4.5), DECK_M);
    assert!((deck_m(5.0, 4.5) - 0.5).abs() < 1e-9);
    assert_eq!(deck_m(3.0, 4.5), DECK_MIN_M);
}
