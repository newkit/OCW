use super::*;
use crate::flora::Species;
use crate::package::{TileKey, WorldPackage};
use crate::road_clear::{PlantShape, RoadSpace, halls};
use crate::tunnels::fixture::{LEVEL, SQUARE_AT, SQUARE_CORNER, square};

const ALL: [[f64; 2]; 2] = [[0.0; 2], [1000.0; 2]];

fn of(pkg: &WorldPackage) -> Vec<Hall> {
    halls(pkg, ALL[0], ALL[1])
}

#[test]
fn a_square_under_a_hill_has_a_room_over_each_corner_outside_the_tubes() {
    let all = of(&square(40.0));
    let [h] = &all[..] else {
        panic!("{} halls", all.len());
    };
    assert_eq!(h.ways, [0, 1, 2]);
    // East and west of the way to the south.
    assert_eq!(h.corners.len(), 2);
    let y = |q: [f64; 2]| h.floor_at(q);
    for q in [SQUARE_AT, SQUARE_CORNER, [507.0, 507.0], [493.0, 507.0]] {
        assert!(y(q).is_some_and(|y| (y - LEVEL).abs() < 1e-6), "{q:?}");
    }
    for q in [[509.5, 509.5], [500.0, 495.5], [512.0, 508.0]] {
        assert_eq!(y(q), None, "{q:?} is beyond its walls");
    }
    let tri = |t: &[P3; 3]| cross(t[0], t[1], t[2]).abs() / 2.0;
    let volumes: f64 = (h.volumes().iter())
        .map(|v| 2.0 * v.half * (v.b[0] - v.a[0]).hypot(v.b[1] - v.a[1]))
        .sum();
    let floor: f64 = h.rooms().map(|t| tri(&t)).sum();
    assert!((1.9..2.1).contains(&(volumes / floor)), "{volumes} {floor}");
}

#[test]
fn a_ring_round_points_has_no_inner_corner() {
    let p = |x: f64, z: f64| [x, 0.0, z];
    let ring = hull(vec![
        p(0.0, 0.0),
        p(2.0, 0.0),
        p(1.0, 0.5),
        p(2.0, 2.0),
        p(0.0, 2.0),
        p(1.0, 0.0),
    ]);
    assert_eq!(ring.len(), 4, "{ring:?}");
    for i in 0..4 {
        assert!(cross(ring[i], ring[(i + 1) % 4], ring[(i + 2) % 4]) < 0.0);
    }
    assert_eq!(groups(vec![p(0.0, 0.0), p(0.9, 0.0), p(5.0, 0.0)]).len(), 2);
}

#[test]
fn a_square_with_little_ground_over_it_or_an_open_way_is_none() {
    assert_eq!(of(&square(COVER_M - 0.1)), []);
    assert_eq!(of(&square(COVER_M + 0.1)).len(), 1);
    let mut pkg = square(40.0);
    let t = pkg.look.tunnels.as_mut().expect("sections");
    t.edges.values_mut().next().expect("a way")[0].kind = SectionKind::Open;
    assert_eq!(of(&pkg), []);
}

/// The corners of a square lay in no tube: what is placed on the hill
/// reached into them, and nothing knew that they are inside.
#[test]
fn nothing_grows_in_a_hall() {
    let shape = PlantShape::of(Species::Lime, 1.0);
    let hit = |over: f64, up: f64| {
        let space = RoadSpace::for_tile(&square(over), TileKey { x: 0, z: 0 });
        let [x, z] = SQUARE_CORNER;
        space.in_tunnel([x, LEVEL + up, z], &shape).is_some()
    };
    assert!(hit(COVER_M + 0.1, COVER_M + 0.1), "its roots in the roof");
    assert!(hit(40.0, 0.0), "on the floor");
    assert!(!hit(40.0, 40.0), "on the hill");
}
