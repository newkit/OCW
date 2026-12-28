//! The road rules' detectors (`ocw_render::road_rules`, spec 4.8.10 part
//! 6, R1 – R10; W2c (0) "count first") on small synthetic packages: each
//! detector finds its case (red) – the kinds of the four pictures of
//! 2026-12-07 – and a plain road gives no finding at all.

use std::collections::BTreeMap;

use bevy::math::Vec2;
use ocw_render::junction_mesh::PackageJunctions;
use ocw_render::road_mesh::Kind;
use ocw_render::road_rules::{RuleReport, measure_package, tile_roads};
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
    // About 400 m × 4 m and what of the two verges lies on the other road,
    // once.
    let area: f32 = r
        .findings
        .iter()
        .filter(|f| f.key == "road.overlap")
        .map(|f| f.value)
        .sum();
    assert!((1500.0..2400.0).contains(&area), "{area}");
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
    if ocw_world::road_dress::KERBS_ENABLED {
        assert!(count(&r, "kerb.on_road") >= 1, "{:?}", r.counts());
    }
    if ocw_world::road_dress::SIDEWALKS_ENABLED {
        assert!(count(&r, "sidewalk.on_road") >= 1, "{:?}", r.counts());
    }
    assert!(count(&r, "road.overlap") >= 1, "{:?}", r.counts());
}

/// Kerbs are off until W2d (spec 4.8.10, decision 2026-12-17): the road
/// rules report no kerb class – no `kerb.on_road`, `kerb.end` or
/// `island.open` finding and none of them in the counts – also for roads
/// with sidewalks (whose kerbs older worlds stored) crossing each other.
#[test]
fn kerbs_off_no_kerb_classes_reported() {
    if ocw_world::road_dress::KERBS_ENABLED {
        return; // the kerbs-off checks only
    }
    let mut a = main_road();
    a.dress.sidewalk_m = [2.0, 2.0];
    a.dress.kerb_m = 0.12;
    let mut b = strip(
        vec![[300.0, 0.0, 400.0], [300.0, 0.0, 600.0]],
        6.0,
        RoadClass::Residential,
    );
    b.dress.sidewalk_m = [2.0, 2.0];
    b.dress.kerb_m = 0.12;
    let r = measure_package(&package((47.0, 9.0), vec![a, b]), None, &[]);
    for k in ocw_render::road_rules::KERB_KEYS {
        assert_eq!(count(&r, k), 0, "{k}: {:?}", r.findings);
        assert!(r.counts().iter().all(|c| c.0 != k), "{k} reported");
    }
}

/// Sidewalks are off together with the kerbs until W2d (spec 4.8.10,
/// decision 2026-12-17): two streets tagged with sidewalks (as an older
/// world stored them) crossing without a junction surface – the road rules
/// report no sidewalk class, neither as a finding nor in the counts.
#[test]
fn sidewalks_off_no_sidewalk_classes_reported() {
    if ocw_world::road_dress::SIDEWALKS_ENABLED {
        return; // the sidewalks-off checks only
    }
    let mut a = main_road();
    a.dress.sidewalk_m = [2.0, 2.0];
    let mut b = strip(
        vec![[300.0, 0.0, 400.0], [300.0, 0.0, 600.0]],
        6.0,
        RoadClass::Residential,
    );
    b.dress.sidewalk_m = [2.0, 2.0];
    let r = measure_package(&package((47.0, 9.0), vec![a, b]), None, &[]);
    for k in ocw_render::road_rules::SIDEWALK_KEYS {
        assert_eq!(count(&r, k), 0, "{k}: {:?}", r.findings);
        assert!(r.counts().iter().all(|c| c.0 != k), "{k} reported");
    }
    // The roads lying on each other are still found.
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
#[ignore = "kerbs and sidewalks off until W2d (spec 4.8.10)"]
fn barriers_on_the_road_and_the_sidewalk() {
    let pkg = barrier_package();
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

/// W2c (5): the same barriers cut at the kerb line – the hedge stops at
/// both sidewalks' outer edges (half the road 3.5 m, the kerb and the
/// sidewalk 2.5 m: about 6.1 m from the centre line), the fence along the
/// sidewalk is left out, the gate stays whole; the road rules find nothing
/// any more, and a second cut changes nothing.
#[test]
#[ignore = "kerbs and sidewalks off until W2d (spec 4.8.10)"]
fn barriers_cut_at_the_kerb_line_break_no_rule() {
    let mut pkg = barrier_package();
    let st = ocw_render::barrier_cut::cut_package(&mut pkg);
    assert_eq!((st.lines, st.cut, st.removed), (2, 2, 1), "{st:?}");
    let lines = &pkg.obstacles.as_ref().unwrap().tiles[&TileKey { x: 0, z: 0 }].lines;
    let hedges: Vec<&LineObstacle> = lines
        .iter()
        .filter(|l| l.kind == ObstacleKind::Hedge)
        .collect();
    assert_eq!(hedges.len(), 2, "{lines:?}");
    for h in &hedges {
        let near_end = h
            .points
            .iter()
            .map(|p| (p[1] - 500.0).abs())
            .fold(f32::MAX, f32::min);
        assert!((5.8..6.8).contains(&near_end), "{near_end} {h:?}");
        assert_eq!(h.height_m, 1.6);
    }
    assert!(!lines.iter().any(|l| l.kind == ObstacleKind::Fence));
    let gate = lines
        .iter()
        .find(|l| l.kind == ObstacleKind::GateLine)
        .unwrap();
    assert_eq!(gate.points, vec![[250.0, 480.0], [250.0, 520.0]]);
    let r = measure_package(&pkg, None, &[]);
    assert_eq!(
        count(&r, "occupancy.barrier_on_road"),
        0,
        "{:?}",
        r.findings
    );
    assert_eq!(
        count(&r, "occupancy.barrier_on_sidewalk"),
        0,
        "{:?}",
        r.findings
    );
    let again = ocw_render::barrier_cut::cut_package(&mut pkg);
    assert_eq!((again.cut, again.removed), (0, 0), "{again:?}");
}

/// The main road with 2.5 m sidewalks, a hedge across it, a fence along
/// its sidewalk and a gate across (no barrier of R10's).
fn barrier_package() -> WorldPackage {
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
    pkg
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
    for k in ocw_render::road_rules::reported_keys() {
        let r = measure_package(&package((47.0, 9.0), vec![]), None, &[]);
        assert!(r.counts().iter().any(|c| c.0 == k));
    }
}

/// A fixture graph (`ocw_world::junction::fixtures`) moved 500 m into the
/// tile, its strips as the world builder writes them, in one package with
/// its road graph; `no_surface`: its junctions stored without a surface
/// (section `JNCT` with no rule – the vertices W2b leaves without one,
/// Tenerife's published package).
fn graph_package(mut g: ocw_world::graph::RoadGraph, no_surface: bool) -> WorldPackage {
    use std::sync::Arc;
    for v in &mut g.vertices {
        v[0] += 500.0;
        v[1] += 500.0;
    }
    for e in &mut g.edges {
        for p in &mut e.points {
            p[0] += 500.0;
            p[1] += 500.0;
        }
    }
    let roads = ocw_world::junction::fixtures::strips(&g)
        .into_iter()
        .map(|(_, s)| s)
        .collect();
    let mut pkg = package((47.0, 9.0), roads);
    if no_surface {
        let index = ocw_world::junction::section::JunctionIndex {
            flags: 0,
            fingerprint: g.fingerprint(),
            vertex_count: g.vertices.len() as u32,
            rules: Default::default(),
            places: Default::default(),
        };
        pkg.junctions = Some(Arc::new(ocw_world::junction::section::JunctionData {
            index: Some(Arc::new(index)),
            strip_edges: None,
            mini_roundabouts: None,
            wire: None,
        }));
    }
    pkg.graph = Some(Arc::new(g));
    pkg
}

/// W2c (1), R1 / I19 at the layer the rider sees (Punta de La Carretera,
/// picture (1)): a 15 % side street ends on a road climbing 6 % at a
/// junction without a surface. Before, its end row lay flat across the
/// other road at the vertex's height – level at its centre only, the
/// other road rising 6 % along the row under it – and its steep strip
/// stood up out of the other road's surface; now every row of it on the
/// other road takes that road's height (and so its slope along the row)
/// at both edges, and it turns back to its own heights past it.
#[test]
fn a_side_street_meets_the_road_level_across_its_whole_width() {
    use ocw_world::junction::fixtures::t_junction;
    let pkg = graph_package(t_junction(RoadClass::Secondary, 0.06, 0.15), true);
    let r = measure_package(&pkg, None, &[]);
    assert_eq!(count(&r, "road.end_step"), 0, "{:?}", r.findings);
    assert_eq!(count(&r, "junction.mouth_step"), 0, "{:?}", r.findings);
    // The same with a junction surface: its mouths meet the strips level.
    let pkg = graph_package(t_junction(RoadClass::Secondary, 0.06, 0.15), false);
    let r = measure_package(&pkg, None, &[]);
    assert_eq!(count(&r, "junction.mouth_step"), 0, "{:?}", r.findings);
    assert_eq!(count(&r, "road.end_step"), 0, "{:?}", r.findings);
}

/// R1 for a side road leaving at a slant from a road 8 % steep: its end
/// row lies askew on the road and takes its slope along the whole row,
/// with a junction surface and without one.
#[test]
fn a_slanting_side_road_takes_the_slope_of_the_road_it_joins() {
    use ocw_world::junction::fixtures::t_junction_at;
    for no_surface in [true, false] {
        let pkg = graph_package(t_junction_at(0.08, 0.10, 50.0), no_surface);
        let r = measure_package(&pkg, None, &[]);
        assert_eq!(
            count(&r, "road.end_step") + count(&r, "junction.mouth_step"),
            0,
            "{no_surface}: {:?}",
            r.findings
        );
    }
}

/// I24 (R11): ground narrower than 1 m between two drawn roads is a
/// sliver – two loose strips side by side 0.6 m apart; 1.5 m apart (a
/// verge of its own) and a plain road are none.
#[test]
fn ground_under_1_m_between_two_roads_is_a_sliver() {
    let side_by_side = |gap: f32| {
        let mut b = main_road();
        for p in &mut b.points {
            p[2] += 7.0 + gap;
        }
        measure_package(&package((47.0, 9.0), vec![main_road(), b]), None, &[])
    };
    let r = side_by_side(0.6);
    assert_eq!(count(&r, "road.sliver"), 1, "{:?}", r.counts());
    // About 400 m × 0.6 m.
    let area = worst(&r, "road.sliver");
    assert!((200.0..280.0).contains(&area), "{area}");
    let r = side_by_side(1.5);
    assert_eq!(count(&r, "road.sliver"), 0, "{:?}", r.findings);
    let r = measure_package(&package((47.0, 9.0), vec![main_road()]), None, &[]);
    assert_eq!(count(&r, "road.sliver"), 0, "{:?}", r.findings);
}

/// W2c (2), R3 / R11 at the layer the rider sees: a side street ending on
/// a road at a junction without a surface (the end conformed to it, W2c
/// (1)) is cut back to the road's edge – no strip on the other road, no
/// ground along the joining line, no step – square and at a slant.
#[test]
fn a_side_street_ends_on_the_edge_of_the_road_it_meets() {
    use ocw_world::junction::fixtures::{t_junction, t_junction_at};
    for (name, g) in [
        ("square", t_junction(RoadClass::Secondary, 0.06, 0.15)),
        ("slant", t_junction_at(0.08, 0.10, 50.0)),
        ("slant back", t_junction_at(0.0, 0.05, 125.0)),
    ] {
        let r = measure_package(&graph_package(g, true), None, &[]);
        for key in ["road.overlap", "road.end_step", "junction.mouth_step"] {
            assert_eq!(count(&r, key), 0, "{name} {key}: {:?}", r.findings);
        }
        // Only the acute corner's own wedge (the corner without its kerb
        // radius, W2c (3)): under a square metre, no sliver along the
        // joining line.
        let wedge: f32 = r
            .findings
            .iter()
            .filter(|f| f.key == "road.sliver")
            .map(|f| f.value)
            .sum();
        assert!(wedge < 1.0, "{name}: {:?}", r.findings);
    }
}

/// Two roads side by side (one-way carriageways, a slip road beside its
/// road): a secondary road 7 m wide along x and a one-way road 3.5 m wide
/// beside it, `gap` m between their edges (negative: lying on each other),
/// `dh` m higher, each its own edge (no vertex in common).
fn side_by_side(gap: f64, dh: f64) -> WorldPackage {
    use ocw_world::junction::fixtures::{Road, graph};
    let z = 3.5 + gap + 1.75;
    let v = [[-100.0, 0.0], [100.0, 0.0], [-100.0, z], [100.0, z]];
    let g = graph(
        &v,
        vec![
            Road::straight(&v, 0, 1, RoadClass::Secondary, 7.0, |s| s * 0.02),
            Road::straight(&v, 2, 3, RoadClass::Tertiary, 3.5, move |s| s * 0.02 + dh),
        ],
    );
    graph_package(g, true)
}

/// W2c (2), R3 / R11 at the drawn meshes: roads side by side at one
/// height become one surface – a 0.6 m gap closed, a road lying 1 m on
/// the other cut back to its edge (the lower road's edge on the higher
/// road's: one shared line); at different heights (0.5 m) they stay
/// apart, the ground between them is left for W4b's bank.
#[test]
fn roads_side_by_side_become_one_surface() {
    for gap in [0.6, 0.0, -1.0] {
        let r = measure_package(&side_by_side(gap, 0.0), None, &[]);
        // (Only the corners between the round ends of the two roads.)
        assert!(area(&r, "road.sliver") < 1.0, "{gap}: {:?}", r.findings);
        assert_eq!(count(&r, "road.overlap"), 0, "{gap}: {:?}", r.findings);
    }
    // 1.5 m apart: a verge of its own, left.
    let r = measure_package(&side_by_side(1.5, 0.0), None, &[]);
    assert_eq!(count(&r, "road.sliver"), 0, "{:?}", r.findings);
    // At different heights: not paved together.
    let r = measure_package(&side_by_side(0.6, 0.5), None, &[]);
    assert_eq!(count(&r, "road.sliver"), 1, "{:?}", r.findings);
}

fn area(r: &RuleReport, key: &str) -> f32 {
    r.findings
        .iter()
        .filter(|f| f.key == key)
        .map(|f| f.value)
        .sum()
}

/// I18 (v-next) on ways lying on each other as loose strips, which nothing
/// makes one surface: each case of 2026-12-26 is found with its area – a
/// track along a road, one way mapped twice, two roads crossing without a
/// surface –, a bridge over the road is no finding, and two carriageways
/// less than a way's headroom apart are the listed class.
#[test]
fn every_way_on_a_way_is_found() {
    let main = || {
        strip(
            vec![[100.0, 0.0, 500.0], [500.0, 0.0, 500.0]],
            6.0,
            RoadClass::Residential,
        )
    };
    let on = |points: Vec<[f32; 3]>, w: f32| {
        let pkg = package(
            (47.0, 9.0),
            vec![main(), strip(points, w, RoadClass::Track)],
        );
        let r = measure_package(&pkg, None, &[]);
        (area(&r, "road.overlap"), area(&r, "road.overlap.apart"))
    };
    let near = |got: f32, want: f32| assert!((got - want).abs() < 0.12 * want, "{got} for {want}");
    // Half on the road, 200 m long, with a verge on that side.
    let (a, apart) = on(vec![[200.0, 0.03, 503.0], [400.0, 0.03, 503.0]], 3.0);
    assert!((300.0..520.0).contains(&a), "{a}");
    assert_eq!(apart, 0.0);
    // The same way twice, exactly on itself.
    near(
        on(vec![[100.0, 0.0, 500.0], [500.0, 0.0, 500.0]], 6.0).0,
        2400.0,
    );
    // Flat across it.
    let a = on(vec![[300.0, 0.0, 450.0], [300.0, 0.0, 550.0]], 3.0).0;
    assert!((18.0..40.0).contains(&a), "{a}");
    // Over it on a bridge.
    assert_eq!(
        on(vec![[300.0, 5.0, 450.0], [300.0, 5.0, 550.0]], 3.0),
        (0.0, 0.0)
    );
    // Over it without room for anything: listed.
    let (a, apart) = on(vec![[300.0, 0.8, 450.0], [300.0, 0.8, 550.0]], 3.0);
    // (Its verges come down to the road's height beside it.)
    assert!(a < apart, "{a}");
    near(apart, 18.0);
}

/// The networks of 2026-12-26 with their road graph, as both apps draw
/// them: (name, graph).
fn ways_on_ways() -> Vec<(&'static str, ocw_world::graph::RoadGraph)> {
    use ocw_world::junction::fixtures::{Road, graph};
    let road = |v: &[[f64; 2]], a, b, class, w, h: f64| {
        Road::straight(v, a, b, class, w, move |s| 0.02 * s + h)
    };
    let (res, track) = (RoadClass::Residential, RoadClass::Track);
    let v = [[-100.0, 0.0], [100.0, 0.0]];
    let along = [v[0], v[1], [-100.0, 2.0], [100.0, 2.0]];
    let cross = [v[0], v[1], [10.0, -60.0], [10.0, 60.0]];
    let slant = [v[0], v[1], [-100.0, -12.0], [100.0, 12.0]];
    let level =
        |v: &[[f64; 2]], a, b, class, w, h: f64| Road::straight(v, a, b, class, w, move |_| h);
    vec![
        (
            "a track along a road",
            graph(
                &along,
                vec![
                    road(&along, 0, 1, res, 6.0, 0.0),
                    road(&along, 2, 3, track, 3.0, 0.08),
                ],
            ),
        ),
        (
            "one way twice",
            graph(
                &[v[0], v[1], v[0], v[1]],
                vec![
                    road(&[v[0], v[1], v[0], v[1]], 0, 1, track, 3.0, 0.0),
                    road(&[v[0], v[1], v[0], v[1]], 2, 3, track, 3.0, 0.0),
                ],
            ),
        ),
        (
            "a crossing without a surface",
            graph(
                &cross,
                vec![
                    level(&cross, 0, 1, res, 6.0, 0.0),
                    level(&cross, 2, 3, track, 3.0, 0.1),
                ],
            ),
        ),
        (
            "a flat crossing",
            graph(
                &slant,
                vec![
                    level(&slant, 0, 1, res, 5.0, 0.0),
                    level(&slant, 2, 3, track, 3.0, -0.06),
                ],
            ),
        ),
    ]
}

/// R3 (v-next) at the drawn tile and under the rider's wheels: wherever a
/// way of these networks goes there is exactly one carriageway, no
/// `road.overlap`, no hole where the smaller way was cut back, and the
/// height the server and the prediction ride – along both ways, on the
/// middle and beside it – is the height of that surface.
#[test]
fn there_is_one_surface_and_every_way_rides_it() {
    use ocw_world::RoadNetwork;
    for (name, g) in ways_on_ways() {
        let pkg = graph_package(g, true);
        let r = measure_package(&pkg, None, &[]);
        assert_eq!(count(&r, "road.overlap"), 0, "{name}: {:?}", r.findings);
        assert_eq!(count(&r, "road.end_step"), 0, "{name}: {:?}", r.findings);
        let pj = PackageJunctions::new(&pkg);
        let key = TileKey { x: 0, z: 0 };
        let drawn = tile_roads(&pkg, pj.as_ref(), key);
        let net =
            RoadNetwork::new(pkg.graph.clone().expect("a graph")).with_package_junctions(&pkg);
        let mut worst = (0.0f64, String::new());
        for (ei, e) in net.graph().edges.iter().enumerate() {
            let (a, b) = (e.points[0], e.points[1]);
            let len = (b[0] - a[0]).hypot(b[1] - a[1]);
            let u = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
            for k in 4..(2.0 * len) as usize - 4 {
                let s = 0.5 * k as f64;
                for side in [0.0, -0.35, 0.35] {
                    let o = side * e.width_m;
                    let p = [a[0] + u[0] * s - u[1] * o, a[1] + u[1] * s + u[0] * o];
                    let mut hits = Vec::new();
                    // (Two edges may leave a centimetre of verge between
                    // them.)
                    for dz in [0.0, 0.03, -0.03] {
                        let q = Vec2::new(p[0] as f32, p[1] as f32 + dz);
                        if hits.is_empty() {
                            drawn.index.each_at(q, |t, h| {
                                if t.kind == Kind::Surface as u8 {
                                    hits.push(f64::from(h - ocw_render::ROAD_SURFACE_LIFT_M));
                                }
                            });
                        }
                    }
                    // One surface (on a shared edge the same height twice).
                    let (lo, hi) = hits
                        .iter()
                        .fold((f64::MAX, f64::MIN), |m, h| (m.0.min(*h), m.1.max(*h)));
                    assert!(!hits.is_empty(), "{name}: hole on {ei} at {s} {side}");
                    assert!(hi - lo < 2e-3, "{name}: {ei} at {s} {side}: {hits:?}");
                    // Close to the bigger way's edge the ridden height
                    // leads evenly over what is drawn as an edge.
                    let near = (net.graph().edges.iter().enumerate())
                        .filter(|(o, _)| *o != ei)
                        .any(|(o, x)| {
                            let d = net.geometry(o).nearest_s(p).1 - 0.5 * x.width_m;
                            (-0.05..3.0).contains(&d)
                        });
                    let off = (net.surface_height(ei, s, p) - lo).abs();
                    assert!(off < 0.11, "{name}: ridden {off} m off {ei} at {s} {side}");
                    if !near && off > worst.0 {
                        worst = (off, format!("{ei} at {s} {side}"));
                    }
                }
            }
        }
        assert!(
            worst.0 < 0.01,
            "{name}: ridden {} m off {}",
            worst.0,
            worst.1
        );
    }
}

/// The far roads (spec 4.5 *Roads by distance*) are one surface too: no
/// carriageway over another one beyond the near distance, and no more verge
/// under anything than near (two verges at one height are ground on ground;
/// at most 0.5 % of the ground more, measured 0.34 %).
#[test]
fn far_roads_are_one_surface() {
    use ocw_render::package::{MeshArrays, tile_road_meshes};
    use ocw_render::road_holes::tri_at;
    let (lo, hi) = ([400.0, 480.0], [600.0, 520.0]);
    // Points covered at all and more than once, by whatever it is.
    let anything = |m: &MeshArrays| {
        let tris: Vec<[bevy::math::Vec3; 3]> = (m.indices.as_chunks::<3>().0.iter())
            .map(|t| t.map(|i| bevy::math::Vec3::from(m.positions[i as usize])))
            .collect();
        let (mut on, mut twice) = (0, 0);
        for i in 0..800 {
            for k in 0..160 {
                let p = Vec2::new(lo[0] + 0.13 + 0.25 * i as f32, 480.07 + 0.25 * k as f32);
                let n = tris.iter().filter(|t| tri_at(t, p).is_some()).count();
                on += usize::from(n > 0);
                twice += usize::from(n > 1);
            }
        }
        [on, twice]
    };
    for (name, g) in ways_on_ways() {
        let pkg = graph_package(g, true);
        let pj = PackageJunctions::new(&pkg);
        let tile = &pkg.tiles[&TileKey { x: 0, z: 0 }];
        let m = tile_road_meshes(&pkg, tile, &[], None, pj.as_ref());
        let ([on, twice], [near_on, near_twice]) = (anything(&m.far), anything(&m.roads));
        println!("{name}: far {twice} of {on} twice, near {near_twice} of {near_on}");
        assert!(on > 5000, "{name}: {on}");
        assert!(
            twice * 200 < near_twice * 200 + on,
            "{name}: {twice} of {on} twice, near {near_twice} of {near_on}"
        );
        let [twice, road] = twice_drawn(&[m.far], lo, hi);
        assert!(road > 500.0, "{name}: {road}");
        assert!(twice * 200.0 < road, "{name}: {twice} of {road} m² twice");
    }
}

/// A road bends on the very edge between two tiles and another begins
/// there: the tile beside it draws nothing of the bend and still leaves the
/// ground to it (Black Forest north, 2026-12-26: 3 m² of a side road on it).
#[test]
fn a_bend_on_the_edge_of_two_tiles_is_one_surface() {
    use ocw_world::junction::fixtures::{Road, graph};
    let (res, track) = (RoadClass::Residential, RoadClass::Track);
    // Exactly on it, and where only `f32` puts it there.
    for x in [1000.0, 999.999_99] {
        let v = [[990.0, 470.0], [x, 500.0], [960.0, 522.0], [1040.0, 480.0]];
        let mut bend = Road::straight(&v, 0, 2, res, 5.0, |_| 10.0);
        bend.points = vec![v[0], v[1], v[2]];
        let g = graph(
            &v,
            vec![bend, Road::straight(&v, 1, 3, track, 5.0, |_| 10.0)],
        );
        let mut pkg = package((47.0, 9.0), Vec::new());
        let mut roads: std::collections::BTreeMap<TileKey, Vec<RoadStrip>> = Default::default();
        for ei in 0..g.edges.len() {
            for (k, s) in ocw_world::junction::strips_of(&g, ei, 1000.0, |_, _, _| true) {
                roads.entry(k).or_default().push(s);
            }
        }
        assert_eq!(roads.len(), 2);
        let plain = pkg.tiles.values().next().expect("a tile").clone();
        for (k, r) in roads {
            let mut t = plain.clone();
            t.key = k;
            t.roads = r;
            pkg.tiles.insert(k, t);
        }
        pkg.graph = Some(std::sync::Arc::new(g));
        let r = measure_package(&pkg, None, &[]);
        assert_eq!(count(&r, "road.overlap"), 0, "{x}: {:?}", r.findings);
    }
}

/// A road that leaves a grid block at a bend and comes back is three edges,
/// the published tile files name the first for both strips in the first
/// tile (Black Forest north, way 26999810): each strip is its own edge's,
/// and the road lies nowhere on itself.
#[test]
fn a_road_that_leaves_a_block_and_comes_back_is_one_surface() {
    use ocw_world::junction::fixtures::{Road, graph};
    use ocw_world::junction::section::{JunctionData, StripEdges};
    let v = [
        [989.0, 479.0],
        [1000.0, 500.0],
        [1000.0, 501.24],
        [967.0, 522.0],
    ];
    let res = RoadClass::Residential;
    let road = |from: u32, to: u32| Road::straight(&v, from, to, res, 5.0, |_| 10.0);
    let mut out = road(1, 2);
    out.points = vec![v[1], [1000.5, 501.0], v[2]];
    let mut g = graph(&v, vec![road(0, 1), out, road(2, 3)]);
    g.edges.iter_mut().for_each(|e| e.osm_way = 7);
    let mut pkg = package((47.0, 9.0), Vec::new());
    let mut roads: BTreeMap<TileKey, Vec<RoadStrip>> = Default::default();
    for ei in 0..g.edges.len() {
        for (k, s) in ocw_world::junction::strips_of(&g, ei, 1000.0, |_, _, _| true) {
            let one = ei != 1 && k.x == 1;
            if !one {
                roads.entry(k).or_default().push(s);
            }
        }
    }
    let (west, east) = (TileKey { x: 0, z: 0 }, TileKey { x: 1, z: 0 });
    assert_eq!((roads[&west].len(), roads[&east].len()), (2, 1));
    let plain = pkg.tiles.values().next().expect("a tile").clone();
    for (k, r) in roads {
        let mut t = plain.clone();
        t.key = k;
        t.roads = r;
        pkg.tiles.insert(k, t);
    }
    pkg.junctions = Some(std::sync::Arc::new(JunctionData {
        strip_edges: Some(StripEdges {
            fingerprint: g.fingerprint(),
            tiles: BTreeMap::from([(west, vec![0, 0]), (east, vec![1])]),
        }),
        ..Default::default()
    }));
    pkg.graph = Some(std::sync::Arc::new(g));
    let pj = PackageJunctions::new(&pkg).expect("junctions");
    let g = pkg.graph.as_deref().expect("graph");
    let edges = pj.strip_edges(g, west, &pkg.tiles[&west].roads);
    assert_eq!(edges, vec![Some(0), Some(2)]);
    let r = measure_package(&pkg, None, &[]);
    assert_eq!(count(&r, "road.overlap"), 0, "{:?}", r.findings);
}

/// How often the drawn carriageways (`meshes`: the final road meshes, as
/// the app uploads them) cover each point of the box twice within 0.3 m,
/// and at all (m²).
fn twice_drawn(meshes: &[ocw_render::package::MeshArrays], lo: [f32; 2], hi: [f32; 2]) -> [f32; 2] {
    use ocw_render::road_holes::tri_at;
    let tris: Vec<[bevy::math::Vec3; 3]> = meshes
        .iter()
        .flat_map(|m| {
            m.indices.as_chunks::<3>().0.iter().filter_map(|t| {
                let kind = ocw_render::road_mesh::decode_b(m.uvs_b[t[0] as usize][0]).1;
                (kind == Kind::Surface as u8)
                    .then(|| t.map(|i| bevy::math::Vec3::from(m.positions[i as usize])))
            })
        })
        .collect();
    const STEP: f32 = 0.2;
    let mut out = [0.0; 2];
    for i in 0..((hi[0] - lo[0]) / STEP) as u32 {
        for k in 0..((hi[1] - lo[1]) / STEP) as u32 {
            let p = Vec2::new(
                lo[0] + (i as f32 + 0.487) * STEP,
                lo[1] + (k as f32 + 0.513) * STEP,
            );
            let mut h: Vec<f32> = tris
                .iter()
                .filter_map(|t| tri_at(t, p).filter(|h| h.1).map(|h| h.0))
                .collect();
            h.sort_by(f32::total_cmp);
            out[0] += f32::from(u8::from(h.windows(2).any(|w| w[1] - w[0] <= 0.3)));
            out[1] += f32::from(u8::from(!h.is_empty()));
        }
    }
    out.map(|n| n * STEP * STEP)
}

/// The open stretch of a tunnel is road like any other (the review of
/// 2026-12-26: it was drawn after the roads had been cut at each other, up
/// to 102 m² of it over the road beside it in Tenerife, and `road.overlap`
/// said 0): a track on the open metres in front of a portal gives way to it
/// in what the app draws, the detector sees that surface, and the track is
/// ridden at its height.
#[test]
fn an_open_tunnel_stretch_is_one_surface_with_the_road_beside_it() {
    use ocw_world::junction::fixtures::{Road, graph};
    use ocw_world::tunnels::{Section, SectionKind, TunnelSections};
    let v = [
        [300.0, 500.0],
        [380.0, 500.0],
        [600.0, 500.0],
        [700.0, 500.0],
        [310.0, 501.5],
        [430.0, 501.5],
    ];
    let main = |a: u32, b: u32| Road::straight(&v, a, b, RoadClass::Secondary, 6.5, |_| 100.0);
    let mut g = graph(
        &v,
        vec![
            main(0, 1),
            main(1, 2),
            main(2, 3),
            Road::straight(&v, 4, 5, RoadClass::Track, 3.0, |_| 100.04),
        ],
    );
    g.edges[1].tunnel = true;
    let id = g.edges[1].id.0;
    let mut pkg = ocw_world::passages::fixture::package("Hill", g, &|_, _| 99.5);
    let sec = |from, to, kind| Section { from, to, kind };
    pkg.look.tunnels = Some(TunnelSections {
        edges: BTreeMap::from([(
            id,
            vec![
                sec(0.0, 60.0, SectionKind::Open),
                sec(60.0, 200.0, SectionKind::Bored),
                sec(200.0, 220.0, SectionKind::Open),
            ],
        )]),
    });
    let key = TileKey { x: 0, z: 0 };
    let pj = PackageJunctions::new(&pkg);
    let m =
        ocw_render::package::tile_road_meshes(&pkg, &pkg.tiles[&key], &[], None, pj.as_ref()).roads;
    let [twice, all] = twice_drawn(&[m], [320.0, 494.0], [436.0, 506.0]);
    assert!(all > 700.0, "{all}");
    assert!(twice < 0.5, "{twice} m² of {all} drawn twice");
    // So it is with the junctions of one piece of work, which are what the
    // apps draw with, and in the roads as drawn from afar.
    let work = pj.as_ref().map(PackageJunctions::fresh);
    let m = ocw_render::package::tile_road_meshes(&pkg, &pkg.tiles[&key], &[], None, work.as_ref());
    for m in [m.roads, m.far] {
        let [twice, there] = twice_drawn(&[m], [320.0, 494.0], [436.0, 506.0]);
        assert!((there - all).abs() < 0.1 * all, "{there} of {all}");
        assert!(twice < 0.5, "{twice} m² of {there} drawn twice");
    }
    let r = measure_package(&pkg, None, &[]);
    assert_eq!(count(&r, "road.overlap"), 0, "{:?}", r.findings);
    // The detector looks at the open stretch …
    let drawn = tile_roads(&pkg, pj.as_ref(), key);
    let there = drawn.carriageway_heights(410.0, 497.7);
    assert!(!there.is_empty(), "the detector knows the open stretch");
    assert!(there.iter().all(|h| (h - 100.0).abs() < 1e-3), "{there:?}");
    // … and finds the track on it where nothing makes them one.
    let there = |settle: bool| {
        let t = ocw_render::junction_mesh::shape_tile(
            pkg.graph.as_deref().expect("a graph"),
            pj.as_ref().expect("junctions"),
            key,
            1000.0,
            &pkg.tiles[&key].roads,
            &Default::default(),
        )
        .with_tunnels(
            pj.as_ref().expect("junctions"),
            key,
            1000.0,
            &pkg.tiles[&key].roads,
            pkg.look.tunnels.as_ref(),
        );
        let ctx = ocw_render::road_mesh::RoadContext {
            colours: None,
            ground: &|_, _| None,
            deck: &|_| false,
            style: &Default::default(),
            dead_ends: &[],
            clip: None,
            passages: None,
        };
        let m = ocw_render::junction_mesh::drawn_tile(&t, &ctx, settle).meshes;
        twice_drawn(&[m.roads], [385.0, 494.0], [425.0, 506.0])[0]
    };
    let (raw, one) = (there(false), there(true));
    assert!(raw > 100.0 && one < 0.5, "{raw} -> {one}");
    // The track is ridden on the road's surface, before the portal and on
    // the open stretch; the road notices nothing.
    let net = ocw_world::RoadNetwork::new(pkg.graph.clone().expect("a graph"))
        .with_package_junctions(&pkg);
    for x in [340.0, 390.0, 420.0] {
        let h = net.surface_height(3, x - 310.0, [x, 501.5]);
        assert!((h - 100.0).abs() < 1e-6, "{x}: {h}");
    }
    assert!((net.surface_height(1, 30.0, [410.0, 501.5]) - 100.0).abs() < 1e-6);
}

/// A road crosses the corner of a tile: which of its points lie in the
/// corner depends on where the counting began, and a road a grid block's
/// line cut counts from the cut, its strips from the whole road's start.
/// The tile of the corner took the piece for a neighbour's and left a hole
/// of 11 m² (Black Forest north, way 908428840 at (2000, 4002), the review
/// of 2026-12-26).
#[test]
fn a_road_across_a_tiles_corner_has_no_hole() {
    use ocw_world::junction::fixtures::{Road, graph};
    let track = |from: [f64; 2]| {
        let v = [from, [900.0, 903.0]];
        graph(
            &v,
            vec![Road::straight(&v, 0, 1, RoadClass::Track, 3.0, |_| 10.0)],
        )
    };
    let corner = TileKey { x: 0, z: 1 };
    let mut seen = 0;
    for k in 0..10 {
        // The edge begins at the cut, the strips count from 0 – 4.5 m before.
        let before = 0.5 * f64::from(k) * std::f64::consts::FRAC_1_SQRT_2;
        let whole = track([1050.0 + before, 1053.0 + before]);
        let mut pkg = package((47.0, 9.0), Vec::new());
        let plain = pkg.tiles.values().next().expect("a tile").clone();
        for (x, z) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let key = TileKey { x, z };
            let t = Tile {
                key,
                ..plain.clone()
            };
            pkg.tiles.insert(key, t);
        }
        for (k, s) in ocw_world::junction::strips_of(&whole, 0, 1000.0, |_, _, _| true) {
            seen += usize::from(k == corner);
            pkg.tiles.get_mut(&k).expect("a tile").roads.push(s);
        }
        pkg.graph = Some(std::sync::Arc::new(track([1050.0, 1053.0])));
        let h = ocw_render::road_holes::measure_package(&pkg, None);
        assert_eq!(h.findings().count(), 0, "{k}: {:?}", h.places);
        assert!(h.opened.is_empty(), "{k}: {:?}", h.opened);
        let r = measure_package(&pkg, None, &[]);
        assert_eq!(count(&r, "road.overlap"), 0, "{k}: {:?}", r.findings);
    }
    assert!((2..10).contains(&seen), "{seen}");
}

/// `roads` over four tiles round (1000, 1000), the strips cut from `whole`
/// (the build's roads), the graph `cut` (the grid's).
fn four_tiles(
    whole: &ocw_world::graph::RoadGraph,
    cut: ocw_world::graph::RoadGraph,
) -> WorldPackage {
    four_tiles_at([0, 0], whole, cut)
}

/// The same with the first tile `at`.
fn four_tiles_at(
    at: [i32; 2],
    whole: &ocw_world::graph::RoadGraph,
    cut: ocw_world::graph::RoadGraph,
) -> WorldPackage {
    let mut pkg = package((47.0, 9.0), Vec::new());
    let plain = pkg.tiles.values().next().expect("a tile").clone();
    for (x, z) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        let key = TileKey {
            x: at[0] + x,
            z: at[1] + z,
        };
        let t = Tile {
            key,
            ..plain.clone()
        };
        pkg.tiles.insert(key, t);
    }
    for e in 0..whole.edges.len() {
        for (k, s) in ocw_world::junction::strips_of(whole, e, 1000.0, |_, _, _| true) {
            pkg.tiles.get_mut(&k).expect("a tile").roads.push(s);
        }
    }
    pkg.graph = Some(std::sync::Arc::new(cut));
    pkg
}

/// Nothing lies on anything and the cut opened no hole.
fn one_surface(pkg: &WorldPackage, what: &str) {
    let h = ocw_render::road_holes::measure_package(pkg, None);
    assert!(h.opened.is_empty(), "{what}: {:?}", h.opened);
    let r = measure_package(pkg, None, &[]);
    assert_eq!(count(&r, "road.overlap"), 0, "{what}: {:?}", r.findings);
}

/// A grid block's line cuts a road inside the corner of a tile that none of
/// its strips' points lie in: the strip belongs to the road before the line
/// and is drawn to the tile's edge, along the road after it. Taken for the
/// next tile's, it left a hole of up to 11 m² (Tenerife at (9000, -21002),
/// Black Forest north at (4001, -10003)).
#[test]
fn a_road_cut_inside_a_tiles_corner_has_no_hole() {
    use ocw_world::junction::fixtures::{Road, graph};
    let mut seen = 0;
    for k in 0..10 {
        let before = 0.5 * f64::from(k) * std::f64::consts::FRAC_1_SQRT_2;
        for turned in [false, true] {
            let mut v = vec![
                [1050.0 + before, 1052.0 + before],
                [998.0, 1000.0],
                [901.0, 903.0],
            ];
            if turned {
                v.reverse();
            }
            let road = |v: &[[f64; 2]], a, b| {
                Road::straight(v, a, b, RoadClass::Residential, 5.0, |_| 10.0)
            };
            let whole = graph(&v, vec![road(&v, 0, 2)]);
            let cut = graph(&v, vec![road(&v, 0, 1), road(&v, 1, 2)]);
            let pkg = four_tiles(&whole, cut);
            seen += usize::from(pkg.tiles[&TileKey { x: 0, z: 1 }].roads.is_empty());
            one_surface(&pkg, &format!("{k} {turned}"));
        }
    }
    assert!((4..20).contains(&seen), "{seen}");
}

/// A strip has a point a few millimetres before a tile's edge, where a grid
/// block's line cut its road: the road's last segment, a few millimetres
/// long, pointed up to 15° off in `f32` metres this far out, and the wedge
/// beside its end was drawn by neither tile (0.6 m², Black Forest north at
/// (23534, 30000)).
#[test]
fn a_strips_point_just_before_a_tiles_edge_opens_no_wedge() {
    use ocw_world::junction::fixtures::{Road, graph};
    let (x, z) = (23533.432151440527, 30000.0);
    for d in [0.003, 0.008, 0.011, 0.05] {
        for (dx, dz) in [(0.165, 0.986), (0.707, 0.707), (0.9, 0.436)] {
            for turned in [false, true] {
                // A strip has a point every 5 m.
                let l = 20.0 + d;
                let mut v = vec![
                    [x + dx * l, z + dz * l],
                    [x, z],
                    [x - dx * 40.0, z - dz * 40.0],
                ];
                if turned {
                    for q in &mut v {
                        *q = [2.0 * x - q[0], 2.0 * z - q[1]];
                    }
                }
                let road = |v: &[[f64; 2]], a, b| {
                    Road::straight(v, a, b, RoadClass::Residential, 5.0, |_| 10.0)
                };
                let whole = graph(&v, vec![road(&v, 0, 2)]);
                let cut = graph(&v, vec![road(&v, 0, 1), road(&v, 1, 2)]);
                let pkg = four_tiles_at([23, 29], &whole, cut);
                one_surface(&pkg, &format!("{d} {dx} {turned}"));
            }
        }
    }
}

/// A road bends a centimetre before a tile's edge: the strip ended in a
/// segment of a centimetre there, which points anywhere (0.6 m², Black
/// Forest north at (-23999, 33551)). No wedge on either side, also where the
/// road itself is cut at the edge (1.3 m² at (9549, 45998)).
#[test]
fn a_bend_just_before_a_tiles_edge_is_drawn() {
    use ocw_world::junction::fixtures::{Road, graph};
    let z = 33553.493;
    for d in [0.007, 0.0102, 0.06, 0.12] {
        for bend in [-0.3f64, 0.0, 0.3] {
            for turned in [false, true] {
                let side = if turned { 1.0 } else { -1.0 };
                let p = [-24000.0 + side * d, z];
                let leg = |a: f64, l: f64| [p[0] + l * a.cos(), p[1] + l * a.sin()];
                let v = [leg(0.5, side * 31.3), p, leg(0.5 + bend, -side * 40.0)];
                let r = |v: &[[f64; 2]], from, to, points: &[[f64; 2]]| {
                    assert!(v[from as usize] == points[0]);
                    Road {
                        from,
                        to,
                        points: points.to_vec(),
                        class: RoadClass::Secondary,
                        width_m: 6.5,
                        height: Box::new(|_| 10.0),
                    }
                };
                let whole = || graph(&v, vec![r(&v, 0, 2, &v)]);
                // As a grid block's line cuts it: at the edge.
                let k = (-24000.0 - p[0]) / (v[2][0] - p[0]);
                let q = [-24000.0, p[1] + (v[2][1] - p[1]) * k];
                let w = [v[0], q, v[2]];
                let cut = graph(
                    &w,
                    vec![r(&w, 0, 1, &[v[0], p, q]), r(&w, 1, 2, &[q, v[2]])],
                );
                for (cut, name) in [(whole(), "whole"), (cut, "cut")] {
                    let pkg = four_tiles_at([-25, 33], &whole(), cut);
                    one_surface(&pkg, &format!("{d} {z} {bend} {turned} {name}"));
                }
            }
        }
    }
}

/// A road bends a few millimetres past a tile's edge and comes back: the
/// next tile has 16 cm of it, no room for a straight end (0.4 m² of the
/// road on itself, Black Forest north at (13001, 12954)).
#[test]
fn a_road_that_touches_the_next_tile_lies_on_nothing() {
    use ocw_world::junction::fixtures::{Road, graph};
    for past in [0.003, 0.0079, 0.02, 0.05] {
        let v = [
            [12997.304, 12924.872],
            [13000.0 + past, 12953.7156],
            [12997.861, 12972.556],
        ];
        let make = || {
            let road = Road {
                from: 0,
                to: 2,
                points: v.to_vec(),
                class: RoadClass::Residential,
                width_m: 5.0,
                height: Box::new(|_| 10.0),
            };
            graph(&v, vec![road])
        };
        one_surface(
            &four_tiles_at([12, 12], &make(), make()),
            &format!("{past}"),
        );
    }
}

/// A road that ends where it began, beside a tile's edge: which of its two
/// ends a strip there is was read off its first point, which is both (Black
/// Forest north, way 758706743 at (998, 608): 1 m² of it on itself).
#[test]
fn a_loop_at_a_tiles_edge_lies_on_nothing() {
    use ocw_world::junction::fixtures::{Road, graph};
    let v = [[999.64, 611.14], [998.4, 640.0]];
    let make = || {
        let points = vec![
            v[0],
            [1001.49, 598.84],
            [1003.79, 590.18],
            [1000.0, 540.0],
            [930.0, 560.0],
            [935.57, 600.22],
            v[0],
        ];
        let ring = Road {
            from: 0,
            to: 0,
            points,
            class: RoadClass::Residential,
            width_m: 5.0,
            height: Box::new(|_| 10.0),
        };
        let to = Road::straight(&v, 1, 0, RoadClass::Residential, 5.0, |_| 10.0);
        graph(&v, vec![ring, to])
    };
    one_surface(&four_tiles(&make(), make()), "loop");
}

/// A road bends sharply a few millimetres beside a tile's edge: the line
/// that cut the grid's roads made four edges of it, one of them a few
/// millimetres long, and the outside of the bend was not drawn (1.2 m²,
/// Tenerife at (30113, -30000)).
#[test]
fn a_bend_on_a_tiles_edge_is_drawn() {
    use ocw_world::junction::fixtures::{Road, graph};
    for past in [
        -0.02, -0.008, -0.004, -0.002, 0.0, 0.002, 0.004, 0.008, 0.02,
    ] {
        let v = [[516.0, 998.4], [512.0, 1000.0 + past], [511.4, 995.0]];
        let bend = |points: Vec<[f64; 2]>, from, to| Road {
            from,
            to,
            points,
            class: RoadClass::Path,
            width_m: 1.8,
            height: Box::new(|_| 10.0),
        };
        let whole = graph(&v, vec![bend(v.to_vec(), 0, 2)]);
        let cut = if past > 0.0 {
            // Where the two legs cross z = 1000.
            let at = |a: [f64; 2], b: [f64; 2]| {
                let t = (1000.0 - a[1]) / (b[1] - a[1]);
                [a[0] + (b[0] - a[0]) * t, 1000.0]
            };
            let w = [v[0], at(v[0], v[1]), at(v[2], v[1]), v[2]];
            graph(
                &w,
                vec![
                    bend(vec![w[0], w[1]], 0, 1),
                    bend(vec![w[1], v[1], w[2]], 1, 2),
                    bend(vec![w[2], w[3]], 2, 3),
                ],
            )
        } else {
            graph(&v, vec![bend(v.to_vec(), 0, 2)])
        };
        one_surface(&four_tiles(&whole, cut), &format!("{past}"));
    }
}
