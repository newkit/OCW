//! Tests of how parked cars stand on the ground (spec 18B *Parked cars
//! stand on the ground*).

use std::collections::BTreeMap;
use std::sync::Arc;

use ocw_world::RoadNetwork;
use ocw_world::graph::{PROFILE_STEP_M, RoadClass};
use ocw_world::ground::GroundMap;
use ocw_world::package::{ROAD_LIFT_M, Tile, TileKey};
use ocw_world::traffic::{
    Country, EdgeRules as WorldEdge, Parking, ParkingArea, ParkingKind, ParkingOrientation,
    ParkingPlace, TrafficData,
};

use super::parked::{ParkedCar, ParkedCars, SHIFT_M};
use super::stand::{MAX_ACROSS, MAX_ALONG, Refusal, Site, Strips, Wheels};
use super::tests::graph;

/// The road runs along x at this z.
const Z: f64 = 500.0;

fn tile(key: TileKey, h: &dyn Fn(f64, f64) -> f64) -> Tile {
    let o = key.origin(1000.0);
    let n = 201;
    Tile {
        key,
        heights: (0..n * n)
            .map(|i| h(o[0] + f64::from(i % n) * 5.0, o[1] + f64::from(i / n) * 5.0) as f32)
            .collect(),
        roads: Vec::new(),
    }
}

/// A residential street from x = 100 to 900 (tile 0, 0), its height
/// `road(x)`, on the ground `h(x, z)`; parking along both sides, and a car
/// park of 40 spaces at (500, 700).
fn street(road: impl Fn(f64) -> f64, h: &dyn Fn(f64, f64) -> f64, ground: bool) -> RoadNetwork {
    let mut g = graph(&[[100.0, Z], [900.0, Z]], &[(0, 1, RoadClass::Residential)]);
    g.edges[0].width_m = 7.0;
    let n = (800.0 / PROFILE_STEP_M).ceil() as usize;
    g.edges[0].profile = (0..=n)
        .map(|i| road(100.0 + (i as f64 * PROFILE_STEP_M).min(800.0)))
        .collect();
    let mut r = WorldEdge::implied(RoadClass::Residential, Country::Li, true);
    r.parking = [Parking {
        place: ParkingPlace::Lane,
        orientation: ParkingOrientation::Parallel,
    }; 2];
    let mut data = TrafficData {
        country: Country::Li,
        edges: BTreeMap::from([(g.edges[0].id, r)]),
        parking: vec![ParkingArea {
            osm_id: 77,
            pos: [500.0, 700.0],
            capacity: 40,
            estimated: false,
            public: true,
            kind: ParkingKind::Surface,
            edge: Some(g.edges[0].id),
            along_m: 400.0,
        }],
        ..Default::default()
    };
    data.sort();
    let map = Arc::new(GroundMap::new(1000.0, 201));
    if ground {
        map.add_tile(&tile(TileKey { x: 0, z: 0 }, h), None, &[]);
    }
    RoadNetwork::new(g)
        .with_traffic(Some(Arc::new(data)), Country::Li)
        .with_ground(Some(map))
}

/// The cars along the street and in the car park.
fn cars(net: RoadNetwork) -> (Vec<ParkedCar>, Vec<ParkedCar>, Arc<RoadNetwork>) {
    let net = Arc::new(net);
    let p = ParkedCars::new(net.clone()).expect("data");
    let (a, b) = p
        .near([500.0, 550.0], 600.0)
        .into_iter()
        .partition(|c| c.edge.is_some());
    (a, b, net)
}

/// Every tyre of `c` is within 2 cm of the drawn ground.
fn touches(net: &RoadNetwork, c: &ParkedCar) {
    let w = Wheels::of(c.class, c.look);
    let mid = [c.pos[0], c.pos[2]];
    let site = Site::new(net, &mut Strips::default(), mid, 4.0, 0.0);
    let (h, r) = (c.heading, [-c.heading[1], c.heading[0]]);
    for f in [-1.0, 1.0] {
        for s in [-1.0, 1.0] {
            let (a, b) = (f * w.half_base - w.back, s * w.half_track);
            // The nearest tyre edge to the ground.
            let gap = [-0.11, 0.0, 0.11]
                .map(|t| {
                    let q = b + t;
                    let p = [mid[0] + h[0] * a + r[0] * q, mid[1] + h[1] * a + r[1] * q];
                    c.pos[1] + ROAD_LIFT_M + c.stand.along * a + c.stand.across * q
                        - site.height(p).unwrap()
                })
                .into_iter()
                .fold(f64::INFINITY, f64::min);
            assert!(gap.abs() < 0.02, "{gap:.3} m under a tyre of {c:?}");
        }
    }
    assert!(c.stand.along.abs() <= MAX_ALONG && c.stand.across.abs() <= MAX_ACROSS);
}

#[test]
fn on_flat_ground_they_stand_level() {
    let (street, park, net) = cars(street(|_| 10.0, &|_, _| 9.9, true));
    assert!(street.len() > 50, "{}", street.len());
    assert!((10..=32).contains(&park.len()), "{}", park.len());
    for c in street.iter().chain(&park) {
        touches(&net, c);
    }
    // On the ground, not on the road's height beside it.
    assert!(
        park.iter()
            .all(|c| (c.pos[1] + ROAD_LIFT_M - 9.9).abs() < 0.01)
    );
}

#[test]
fn on_a_climbing_street_they_pitch_with_it() {
    let road = |x: f64| 10.0 + 0.12 * (x - 100.0);
    let (street_cars, _, net) = cars(street(road, &|x, _| road(x) - 0.1, true));
    assert!(street_cars.len() > 50, "{}", street_cars.len());
    for c in &street_cars {
        touches(&net, c);
        assert!((c.stand.along - 0.12 * c.heading[0]).abs() < 0.005, "{c:?}");
    }
    // Steeper than a parking brake holds: none.
    let road = |x: f64| 10.0 + 0.25 * (x - 100.0);
    let (none, _, _) = cars(street(road, &|x, _| road(x) - 0.1, true));
    assert!(none.is_empty(), "{} on 25 %", none.len());
}

#[test]
fn on_a_crossfall_they_lean_within_the_limit() {
    // The ground beside the road and in the car park falls 6 % southwards.
    let h = |_: f64, z: f64| 9.9 - 0.06 * (z - Z);
    let (_, park, net) = cars(street(|_| 10.0, &h, true));
    assert!(park.len() >= 10, "{}", park.len());
    for c in &park {
        touches(&net, c);
        assert!((c.stand.along + 0.06 * c.heading[1]).abs() < 0.005, "{c:?}");
    }
    // 14 % across the cars of a car park: none. (Their noses point along
    // z: the ground falls along x.)
    let h = |x: f64, z: f64| {
        if z > 600.0 { 0.14 * x } else { 9.9 }
    };
    let (_, park, _) = cars(street(|_| 10.0, &h, true));
    assert!(park.is_empty(), "{} on 14 % across", park.len());
}

#[test]
fn beside_a_drop_they_move_onto_the_road_or_are_not_there() {
    // The street's cars stand with their outer wheels on the verge (7 m of
    // road, two lanes). A gentle verge 0.1 m down: all stay.
    let flat = cars(street(|_| 10.0, &|_, _| 9.9, true)).0;
    // The ground falls away 1 : 1 from 5 m beside the middle on the south.
    let bank = |_: f64, z: f64| 9.9 - (z - Z - 5.0).max(0.0);
    let (some, _, net) = cars(street(|_| 10.0, &bank, true));
    for c in &some {
        touches(&net, c);
    }
    let south = |cars: &[ParkedCar]| cars.iter().filter(|c| c.pos[2] > Z).count();
    let north = |cars: &[ParkedCar]| cars.iter().filter(|c| c.pos[2] < Z).count();
    assert_eq!(north(&some), north(&flat), "the flat side keeps its cars");
    // Those on the bank's side moved in as far as the lane allows.
    let beside = |cars: &[ParkedCar]| {
        let l = cars.iter().filter(|c| c.pos[2] > Z).map(|c| c.lateral);
        l.fold(0.0, f64::max)
    };
    assert!(south(&some) > 10);
    assert!(beside(&some) < beside(&flat) - 0.1, "{}", beside(&some));
    // A steep embankment right beside the road: no car on that side.
    let cliff = |_: f64, z: f64| 9.9 - 1.2 * (z - Z - 2.0).max(0.0);
    let net = Arc::new(street(|_| 10.0, &cliff, true));
    let p = ParkedCars::new(net.clone()).unwrap();
    let left = p.near([500.0, 500.0], 600.0);
    assert_eq!(south(&left), 0);
    let why: Vec<Refusal> = (0..4)
        .flat_map(|x| p.survey((x, 2)))
        .filter_map(|s| s.stands.err())
        .collect();
    assert!(
        !why.is_empty() && why.iter().all(|w| *w != Refusal::NoGround),
        "{why:?}"
    );
    // How far a car moved is told, never more than the most.
    for x in 0..4 {
        for s in p.survey((x, 2)) {
            assert!(s.stands.is_err() || s.stands.unwrap().1 <= SHIFT_M);
        }
    }
}

#[test]
fn a_bridge_deck_and_uneven_ground_get_none() {
    // The ground 6 m under the road between x = 400 and 600 (a way without
    // a bridge tag).
    let h = |x: f64, _: f64| {
        if (400.0..=600.0).contains(&x) {
            4.0
        } else {
            9.9
        }
    };
    let (c, _, _) = cars(street(|_| 10.0, &h, true));
    assert!(!c.is_empty());
    assert!(c.iter().all(|c| !(400.0..=600.0).contains(&c.pos[0])));
    // Rough ground in the car park.
    let h = |x: f64, z: f64| {
        if z > 600.0 {
            9.9 + if ((x + z) / 5.0).round() % 2.0 == 0.0 {
                0.5
            } else {
                0.0
            }
        } else {
            9.9
        }
    };
    let (_, park, net) = cars(street(|_| 10.0, &h, true));
    for c in &park {
        touches(&net, c);
    }
    let level = cars(street(|_| 10.0, &|_, _| 9.9, true)).1;
    assert!(park.len() < level.len() / 2);
}

/// The ground comes with the tiles (a streamed world): no car before its
/// tile, then the same cars as where everything was there from the start,
/// whatever was asked before.
#[test]
fn cars_come_with_their_ground_the_same_for_everyone() {
    let h = |x: f64, z: f64| 9.9 - 0.02 * (x - 500.0) - 0.04 * (z - Z - 6.0).max(0.0);
    let road = |x: f64| 10.0 - 0.02 * (x - 500.0);
    let all = ParkedCars::new(Arc::new(street(road, &h, true))).unwrap();
    let want = all.near([500.0, 550.0], 600.0);
    assert!(want.len() > 40);
    let net = Arc::new(street(road, &h, false));
    let late = ParkedCars::new(net.clone()).unwrap();
    assert!(late.near([500.0, 550.0], 600.0).is_empty());
    assert!(late.near_drawn([500.0, 550.0], 600.0, 100).is_empty());
    net.ground()
        .unwrap()
        .add_tile(&tile(TileKey { x: 0, z: 0 }, &h), None, &[]);
    // Drawn a few spots a frame, the same in the end.
    let mut n = 0;
    while late.near_drawn([500.0, 550.0], 600.0, 5) != want {
        n += 1;
        assert!(n < 400);
    }
    assert_eq!(late.near([500.0, 550.0], 600.0), want);
}
