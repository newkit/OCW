//! The road rules' detectors (`ocw_render::road_rules`, spec 4.8.10 part
//! 6, R1 – R10; W2c (0) "count first") on small synthetic packages: each
//! detector finds its case (red) – the kinds of the four pictures of
//! 2026-12-07 – and a plain road gives no finding at all.

use std::collections::BTreeMap;

use ocw_render::road_rules::{KEYS, RuleReport, measure_package};
use ocw_world::graph::RoadClass;
use ocw_world::obstacles::{LineObstacle, ObstacleKind, Obstacles, TileObstacles};
use ocw_world::package::{RoadStrip, Tile, TileKey};
use ocw_world::road_dress::{Crossing, CrossingKind, Half};
use ocw_world::{RoadCondition, RoadDress, RoadLit, RoadSurface, WorldPackage};

const N: u32 = 101;

fn strip(points: Vec<[f32; 3]>, width: f32, class: RoadClass) -> RoadStrip {
    let mut dress = RoadDress::of_class(class, width);
    dress.edge_m = points
        .windows(2)
        .map(|w| {
            let (a, b) = (w[0], w[1]);
            ((b[0] - a[0]).powi(2) + (b[2] - a[2]).powi(2)).sqrt()
        })
        .sum();
    RoadStrip {
        class,
        width_m: width,
        points,
        surface: RoadSurface::of_class(class),
        dress,
        lit: RoadLit::Unknown,
        condition: RoadCondition::UNKNOWN,
    }
}

/// One flat 1 km tile (ground 1 m below the roads at 0) with `roads`, no
/// road graph (the strips are loose pieces).
fn package(origin: (f64, f64), roads: Vec<RoadStrip>) -> WorldPackage {
    let key = TileKey { x: 0, z: 0 };
    let mut tiles = BTreeMap::new();
    tiles.insert(
        key,
        Tile {
            key,
            heights: vec![-1.0; (N * N) as usize],
            roads,
        },
    );
    WorldPackage {
        name: "Fixture".into(),
        origin,
        tile_size_m: 1000.0,
        samples: N,
        tiles,
        graph: None,
        landuse: None,
        buildings: None,
        bridges: None,
        routes: vec![],
        region: None,
        time_zone: None,
        look: Default::default(),
        obstacles: None,
        places: None,
        junctions: None,
        traffic: None,
        aero: None,
        projection: None,
    }
}

fn count(r: &RuleReport, key: &str) -> usize {
    r.findings.iter().filter(|f| f.key == key).count()
}

fn worst(r: &RuleReport, key: &str) -> f32 {
    r.findings
        .iter()
        .filter(|f| f.key == key)
        .map(|f| f.value)
        .fold(0.0, f32::max)
}

fn main_road() -> RoadStrip {
    strip(
        vec![
            [100.0, 0.0, 500.0],
            [300.0, 0.0, 500.0],
            [500.0, 0.0, 500.0],
        ],
        7.0,
        RoadClass::Secondary,
    )
}

#[test]
fn a_plain_road_breaks_no_rule() {
    let r = measure_package(&package((47.0, 9.0), vec![main_road()]), None, &[]);
    assert!(r.km > 0.39, "{}", r.km);
    assert!(r.findings.is_empty(), "{:?}", r.findings);
}

/// Picture (3): one-way carriageways lying on each other – their strips
/// overlap 4 m wide and the lines of one run across the other (R3, R5).
#[test]
fn strips_lying_on_each_other_overlap() {
    let mut b = main_road();
    for p in &mut b.points {
        p[2] += 3.0;
    }
    let r = measure_package(&package((47.0, 9.0), vec![main_road(), b]), None, &[]);
    assert!(count(&r, "road.overlap") >= 1, "{:?}", r.counts());
    // About 400 m × (4 m − margins) once (the pair counted from one side).
    let area: f32 = r
        .findings
        .iter()
        .filter(|f| f.key == "road.overlap")
        .map(|f| f.value)
        .sum();
    assert!((1200.0..1700.0).contains(&area), "{area}");
    assert!(
        count(&r, "marking.on_foreign_road") >= 1,
        "{:?}",
        r.counts()
    );
}

/// Picture (1), Punta de La Carretera: a steep side street ends inside the
/// lower road, 0.5 m above it (R1, R2).
#[test]
fn a_road_ending_above_another_is_a_step() {
    let side = strip(
        vec![[300.0, 4.5, 530.0], [300.0, 0.5, 501.0]],
        5.0,
        RoadClass::Residential,
    );
    let r = measure_package(&package((47.0, 9.0), vec![main_road(), side]), None, &[]);
    assert_eq!(count(&r, "road.end_step"), 1, "{:?}", r.findings);
    let s = worst(&r, "road.end_step");
    assert!((0.4..0.6).contains(&s), "{s}");
    // Level with it: no step.
    let side = strip(
        vec![[300.0, 4.0, 530.0], [300.0, 0.0, 501.0]],
        5.0,
        RoadClass::Residential,
    );
    let r = measure_package(&package((47.0, 9.0), vec![main_road(), side]), None, &[]);
    assert_eq!(count(&r, "road.end_step"), 0, "{:?}", r.findings);
}

/// Picture (4): pieces of kerb and sidewalk on the road – two roads with
/// sidewalks crossing without a junction surface (R7).
#[test]
fn kerbs_and_sidewalks_of_one_road_on_another() {
    let mut a = main_road();
    a.dress.sidewalk_m = [2.0, 2.0];
    let mut b = strip(
        vec![[300.0, 0.0, 400.0], [300.0, 0.0, 600.0]],
        6.0,
        RoadClass::Residential,
    );
    b.dress.sidewalk_m = [2.0, 2.0];
    let r = measure_package(&package((47.0, 9.0), vec![a, b]), None, &[]);
    assert!(count(&r, "kerb.on_road") >= 1, "{:?}", r.counts());
    assert!(count(&r, "sidewalk.on_road") >= 1, "{:?}", r.counts());
    assert!(count(&r, "road.overlap") >= 1, "{:?}", r.counts());
}

/// Picture (4): half a zebra crossing – the crossing reaches past its
/// strip's end (R9).
#[test]
fn a_crossing_past_its_strips_end_is_cut() {
    let mut a = main_road();
    a.surface = RoadSurface::Asphalt;
    a.dress.crossings.push(Crossing {
        along_m: 0.5,
        kind: CrossingKind::Zebra,
        half: Half::Both,
    });
    let r = measure_package(&package((47.0, 9.0), vec![a.clone()]), None, &[]);
    assert_eq!(count(&r, "crossing.cut"), 1, "{:?}", r.findings);
    // Well inside: whole.
    a.dress.crossings[0].along_m = 100.0;
    let r = measure_package(&package((47.0, 9.0), vec![a]), None, &[]);
    assert_eq!(count(&r, "crossing.cut"), 0, "{:?}", r.findings);
}

/// Picture (4): a hedge through the road and a fence on its sidewalk (R10).
#[test]
fn barriers_on_the_road_and_the_sidewalk() {
    let mut a = main_road();
    a.dress.sidewalk_m = [2.5, 2.5];
    let mut pkg = package((47.0, 9.0), vec![a]);
    let mut o = Obstacles::new(1000.0);
    o.tiles.insert(
        TileKey { x: 0, z: 0 },
        TileObstacles {
            lines: vec![
                LineObstacle {
                    kind: ObstacleKind::Hedge,
                    flags: 0,
                    height_m: 1.6,
                    points: vec![[200.0, 480.0], [200.0, 520.0]],
                },
                // Along the sidewalk's middle, 30 m.
                LineObstacle {
                    kind: ObstacleKind::Fence,
                    flags: 0,
                    height_m: 1.2,
                    points: vec![[350.0, 504.8], [380.0, 504.8]],
                },
                // A gate across is no barrier of R10's.
                LineObstacle {
                    kind: ObstacleKind::GateLine,
                    flags: 0,
                    height_m: 1.2,
                    points: vec![[250.0, 480.0], [250.0, 520.0]],
                },
            ],
            ..Default::default()
        },
    );
    pkg.obstacles = Some(o);
    let r = measure_package(&pkg, None, &[]);
    assert_eq!(
        count(&r, "occupancy.barrier_on_road"),
        1,
        "{:?}",
        r.findings
    );
    let on_road = worst(&r, "occupancy.barrier_on_road");
    assert!((6.0..8.0).contains(&on_road), "{on_road}");
    // The fence along the sidewalk (30 m) and the hedge's two crossings
    // of the sidewalks.
    assert_eq!(
        count(&r, "occupancy.barrier_on_sidewalk"),
        3,
        "{:?}",
        r.findings
    );
    assert!(worst(&r, "occupancy.barrier_on_sidewalk") > 25.0);
}

/// Picture (2), Ada-Landstrasse at 6.00 E: a road stops 5 m short of the
/// border on each side – two packages in two frames, converted through
/// latitude / longitude like two UTM zones (R4).
#[test]
fn a_road_stopping_short_of_the_zone_border() {
    let (lat, w_lon, e_lon) = (47.5, 5.99, 6.0);
    // The border meridian in the west frame (x east from its origin).
    let border = ocw_world::geo::Projection::local(lat, w_lon).project(lat, e_lon)[0] as f32;
    let west = |gap: f32| {
        package(
            (lat, w_lon),
            vec![strip(
                vec![[200.0, 0.0, 500.0], [border - gap, 0.0, 500.0]],
                6.0,
                RoadClass::Secondary,
            )],
        )
    };
    let east = |gap: f32| {
        package(
            (lat, e_lon),
            vec![strip(
                vec![[gap, 0.0, 500.0], [400.0, 0.0, 500.0]],
                6.0,
                RoadClass::Secondary,
            )],
        )
    };
    let r = measure_package(&west(5.0), None, &[&east(5.0)]);
    assert_eq!(count(&r, "road.holes.zone_border"), 1, "{:?}", r.findings);
    let gap = worst(&r, "road.holes.zone_border");
    assert!((9.5..10.8).contains(&gap), "{gap}");
    // Meeting on the border: none.
    let r = measure_package(&west(0.0), None, &[&east(0.0)]);
    assert_eq!(count(&r, "road.holes.zone_border"), 0, "{:?}", r.findings);
}

#[test]
fn every_key_is_a_findings_class() {
    for k in KEYS {
        let r = measure_package(&package((47.0, 9.0), vec![]), None, &[]);
        assert!(r.counts().iter().any(|c| c.0 == k));
    }
}
