use std::collections::{BTreeMap, BTreeSet, HashSet};

use ocw_world::WorldPackage;
use ocw_world::buildings::{Building, BuildingKind, BuildingUse, Roof};
use ocw_world::graph::RoadClass;
use ocw_world::junction::fixtures::{Road, graph};
use ocw_world::package::TileKey;
use ocw_world::passages::fixture::package;

use super::*;

const KEY: TileKey = TileKey { x: 0, z: 0 };

/// A flat house over x0..x1, z0..z1, 6 m high on the ground at 100 m.
fn house(x: [f32; 2], z: [f32; 2]) -> Building {
    Building {
        kind: BuildingKind::House,
        outline: vec![[x[0], z[0]], [x[1], z[0]], [x[1], z[1]], [x[0], z[1]]],
        holes: vec![],
        base_y: 99.5,
        eave_y: 106.0,
        roof: Roof::Flat,
        tags: Default::default(),
        parts: Default::default(),
    }
}

/// A 6 m street (z 497 to 503) running east through one tile.
fn street(class: RoadClass, houses: Vec<Building>) -> WorldPackage {
    let v = [[300.0, 500.0], [700.0, 500.0]];
    let g = graph(&v, vec![Road::straight(&v, 0, 1, class, 6.0, |_| 100.0)]);
    let mut pkg = package("Street", g, &|_, _| 99.92);
    pkg.buildings = Some(BTreeMap::from([(KEY, houses)]));
    pkg
}

fn found(pkg: &WorldPackage) -> Vec<Found> {
    measure_buildings(pkg, &HashSet::new()).found
}

#[test]
fn a_house_a_little_in_the_street_is_cleared_by_narrowing() {
    // 1 m in from the south side (z grows to the south: the right side).
    let f = found(&street(
        RoadClass::Residential,
        vec![house([490.0, 500.0], [502.0, 512.0])],
    ));
    assert_eq!(f.len(), 1);
    let (f, s) = (&f[0], &f[0].strips[0]);
    assert_eq!(f.case(false), Case::Narrow);
    assert!((s.narrow_m - 1.0).abs() < 0.11, "{}", s.narrow_m);
    assert!((s.left_m - 5.0).abs() < 0.11, "{}", s.left_m);
    assert_eq!((s.sides, s.both), ([false, true], false));
    assert!((s.half_free_m - 2.0).abs() < 0.11);
    assert!((stretch_m([s]) - 10.0).abs() <= 1.0);
    // Two lanes do not fit any more; the rider on the right has to move.
    assert!(s.cars && s.lanes_m > s.left_m);
    assert!(
        (s.line_shift_m - 0.1).abs() < 0.06 && !s.line_blocked,
        "{s:?}"
    );
    assert!(s.two_way && f.lane.removed_m2 == 0.0);
    // The road narrowed, nothing is cut; the road whole, 1 of 10 m goes.
    assert_eq!(f.narrowed.removed_m2, 0.0);
    assert!((f.whole.removed_m2 - 10.0).abs() < 3.0, "{:?}", f.whole);
    assert!((f.whole.depth_m - 1.0).abs() < 0.3);
    assert!(f.through.is_empty() && f.junction.is_none());
}

#[test]
fn a_house_beside_the_street_is_not_in_it() {
    let at = |z: f32| {
        let houses = vec![house([490.0, 500.0], [z, z + 10.0])];
        found(&street(RoadClass::Residential, houses))
    };
    assert!(at(507.0).is_empty());
    // Its walls stand clear, but its doorstep lies on the road: told apart,
    // there is nothing to narrow or to cut.
    let f = at(503.2);
    assert_eq!((f.len(), f[0].case(false)), (1, Case::Edge), "{f:?}");
    assert!(f[0].up_m < 1.0 && f[0].whole.removed_m2 == 0.0, "{f:?}");
}

#[test]
fn a_house_across_most_of_the_street_is_cut_back() {
    let f = found(&street(
        RoadClass::Residential,
        vec![house([490.0, 500.0], [497.5, 511.5])],
    ));
    let (f, s) = (&f[0], &f[0].strips[0]);
    assert_eq!(f.case(false), Case::CutBack);
    assert!((s.left_m - 0.5).abs() < 0.11);
    // Half a metre goes to leave 1 m, 5.5 m to clear the whole street.
    assert!((f.narrowed.depth_m - 0.5).abs() < 0.3, "{:?}", f.narrowed);
    assert!((f.whole.depth_m - 5.5).abs() < 0.3, "{:?}", f.whole);
    assert!(!f.narrowed.gone() && !f.whole.gone());
    // A lane for cars: 2.75 m.
    assert!((f.lane.depth_m - 2.25).abs() < 0.3, "{:?}", f.lane);
    // The centre line runs through it over its 10 m.
    assert!((f.through[0].1 - 10.0).abs() <= 1.0);
    assert!(s.line_blocked);
}

#[test]
fn a_shed_on_the_street_would_be_left_out() {
    let f = found(&street(
        RoadClass::Residential,
        vec![house([490.0, 494.0], [497.2, 503.0])],
    ));
    assert_eq!(f[0].case(false), Case::CutBack);
    assert!(f[0].whole.gone());
    assert!(!f[0].narrowed.gone());
}

#[test]
fn houses_on_both_sides_add_up() {
    let (a, b) = (
        house([490.0, 500.0], [500.3, 510.0]),
        house([492.0, 502.0], [490.0, 499.7]),
    );
    // Each alone leaves 3.3 m, together 0.6 m.
    let f = found(&street(RoadClass::Residential, vec![a.clone(), b]));
    assert_eq!(f.len(), 2);
    for f in &f {
        let s = &f.strips[0];
        assert!(
            s.both && s.opposite && s.alone_m > 3.0 && s.left_m < MIN_LEFT_M,
            "{s:?}"
        );
        assert_eq!(f.case(false), Case::CutBack);
    }
    let f = found(&street(RoadClass::Residential, vec![a.clone()]));
    assert_eq!(f[0].case(false), Case::Narrow);
    // A neighbour on the same side is no house opposite.
    let c = house([490.0, 500.0], [501.0, 510.0]);
    let f = found(&street(RoadClass::Residential, vec![a, c]));
    assert!(f[1].strips[0].both && !f[1].strips[0].opposite, "{f:?}");
}

#[test]
fn a_canopy_over_the_street_has_room_for_posts_on_both_sides() {
    let mut roof = house([490.0, 500.0], [495.0, 505.0]);
    roof.eave_y = 103.0;
    roof.tags.building_use = Some(BuildingUse::Canopy);
    let f = found(&street(RoadClass::Service, vec![roof]));
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].strips[0].past, [true, true]);
    assert!(!f[0].through.is_empty());
    assert_eq!(f[0].case(true), Case::Over);
    // Not shown over the road by OSM: a building like any other.
    assert_eq!(f[0].case(false), Case::CutBack);
}

/// A building over a passage 5 m high is out of the way, but for the step
/// drawn at its door.
#[test]
fn a_building_raised_over_the_headroom_is_out_of_the_way() {
    let mut b = house([490.0, 500.0], [490.0, 510.0]);
    b.eave_y = 112.0;
    b.tags.min_height_m = Some(5.0);
    let f = found(&street(RoadClass::Residential, vec![b.clone()]));
    assert!(f.iter().all(|f| f.case(false) == Case::Edge), "{f:?}");
    b.tags.min_height_m = Some(3.0);
    let f = found(&street(RoadClass::Residential, vec![b]));
    assert_eq!(f[0].case(false), Case::CutBack);
}

/// Four 6 m streets meeting at 500, 500.
fn crossroads(house: Building) -> WorldPackage {
    crossing(house, false)
}

/// The same, all under the ground with `tunnel`.
fn crossing(house: Building, tunnel: bool) -> WorldPackage {
    let v = [
        [500.0, 500.0],
        [300.0, 500.0],
        [700.0, 500.0],
        [500.0, 300.0],
        [500.0, 700.0],
    ];
    let road = |to| Road::straight(&v, 0, to, RoadClass::Residential, 6.0, |_| 100.0);
    let mut g = graph(&v, (1..5).map(road).collect());
    for e in &mut g.edges {
        e.tunnel = tunnel;
    }
    let mut pkg = package("Crossroads", g, &|_, _| 99.92);
    pkg.buildings = Some(BTreeMap::from([(KEY, vec![house])]));
    pkg
}

/// On the surface of a crossroads nothing is narrowed.
#[test]
fn a_house_on_a_junction_surface_is_cut_back() {
    let f = found(&crossroads(house([501.5, 511.5], [501.5, 511.5])));
    assert_eq!(f.len(), 1);
    assert!(f[0].junction.is_some());
    assert_eq!(f[0].case(false), Case::Junction);
    assert!(f[0].narrowed.removed_m2 > 0.5, "{:?}", f[0].narrowed);
    // Its corner reaches past the rounded corner onto the roads' own widths.
    assert!(f[0].fill_m2 < f[0].square_m2, "{:?}", f[0]);
}

/// A house over a bridge's or tunnel's road is only counted there.
#[test]
fn a_house_in_a_bridges_profile_is_listed_apart() {
    let mut pkg = street(
        RoadClass::Residential,
        vec![house([490.0, 500.0], [501.5, 511.5])],
    );
    let mut g = pkg.graph.as_deref().expect("roads").clone();
    g.edges[0].bridge = true;
    pkg.graph = Some(g.into());
    let f = found(&pkg);
    assert_eq!(f[0].structures, vec![0]);
    assert_eq!(f[0].case(false), Case::Structure);
}

/// Nor is one over a junction of tunnels cut back for it.
#[test]
fn a_house_over_a_junction_of_tunnels_is_listed_apart() {
    let pkg = crossing(house([501.5, 511.5], [501.5, 511.5]), true);
    let f = found(&pkg);
    assert!(!f.is_empty());
    for f in f {
        assert!(!f.structures.is_empty() && f.junction.is_none(), "{f:?}");
        assert_eq!(f.case(false), Case::Structure);
        assert_eq!(f.whole.removed_m2, 0.0);
    }
    // A spot of a mixed surface belongs to the road nearest to it: to the
    // west one, to the south one.
    let g = pkg.graph.as_deref().expect("roads");
    let all = BTreeSet::from([0, 1, 2, 3]);
    assert_eq!(nearest(g, &all, [495.0, 501.0]), Some(0));
    assert_eq!(nearest(g, &all, [501.0, 505.0]), Some(3));
}

/// Walls off the junction surface, a doorstep on it: nothing to cut.
#[test]
fn a_doorstep_on_a_junction_surface_is_nothing_to_cut() {
    let near = [503.2, 503.6, 504.0, 504.4, 504.8].map(|x| {
        found(&crossroads(house([x, x + 10.0], [x, x + 10.0])))
            .into_iter()
            .next()
    });
    for f in near.iter().flatten() {
        assert_eq!(f.junction.is_some(), f.square_m2 > 0.0, "{f:?}");
        assert_eq!(f.case(false) == Case::Junction, f.square_m2 > 0.0);
    }
}

#[test]
fn left_out_means_most_of_it_is_gone() {
    let cut = |removed_m2, left_m2| Cut {
        removed_m2,
        left_m2,
        ..Default::default()
    };
    assert!(cut(80.0, 20.0).gone() && cut(3.0, 2.5).gone());
    assert!(!cut(70.0, 30.0).gone());
    // A tiny shed that loses next to nothing stays.
    assert!(!cut(0.2, 2.1).gone() && !cut(0.0, 2.0).gone());
}

#[test]
fn the_widest_free_piece() {
    assert_eq!(widest(&[false, true, false, false, true]), (2, 4));
    assert_eq!(widest(&[true, true]), (0, 0));
    assert_eq!(widest(&[false, false]), (0, 2));
}
