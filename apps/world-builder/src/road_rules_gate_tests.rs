//! The road rules as gates of the build (spec 4.8.10 W2c (7)): a package
//! measured as the build's last check measures it (`road_rules_cmd::check`
//! on the meshes both apps draw, then `findings::check_report`) – a plain
//! road passes, a planted barrier on the road or on the sidewalk (I23)
//! fails the build like a plant on a road (I1) or a hole (I14), a road on a
//! road does too (R3, I18; v-next), and the rules still open (4.8.10 Q11:
//! steps, kerbs and sidewalks on the road, cut crossings) are reported and
//! fail only a strict build.

use std::collections::BTreeMap;

use ocw_world::graph::RoadClass;
use ocw_world::obstacles::{LineObstacle, ObstacleKind, Obstacles, TileObstacles};
use ocw_world::package::{RoadStrip, Tile, TileKey};
use ocw_world::road_dress::{Crossing, CrossingKind, Half};
use ocw_world::{RoadCondition, RoadDress, RoadLit, RoadSurface, WorldPackage};
use ocw_worldgen::findings::{Mode, ROAD_RULES_OPEN, StageCheck, check_report, classify};
use ocw_worldgen::lint::LintReport;

const N: u32 = 101;

fn strip(points: Vec<[f32; 3]>, width: f32, class: RoadClass) -> RoadStrip {
    let mut dress = RoadDress::of_class(class, width);
    dress.edge_m = points
        .windows(2)
        .map(|w| ((w[1][0] - w[0][0]).powi(2) + (w[1][2] - w[0][2]).powi(2)).sqrt())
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

/// A secondary road 7 m wide along x with 2.5 m sidewalks.
fn main_road() -> RoadStrip {
    let mut s = strip(
        vec![
            [100.0, 0.0, 500.0],
            [300.0, 0.0, 500.0],
            [500.0, 0.0, 500.0],
        ],
        7.0,
        RoadClass::Secondary,
    );
    s.dress.sidewalk_m = [2.5, 2.5];
    s
}

/// One flat 1 km tile (ground 1 m below the roads) with `roads` and
/// `lines` (barriers).
fn package(roads: Vec<RoadStrip>, lines: Vec<LineObstacle>) -> WorldPackage {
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
    let obstacles = (!lines.is_empty()).then(|| {
        let mut o = Obstacles::new(1000.0);
        o.tiles.insert(
            key,
            TileObstacles {
                lines,
                ..Default::default()
            },
        );
        o
    });
    WorldPackage {
        name: "Fixture".into(),
        origin: (47.0, 9.0),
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
        obstacles,
        places: None,
        junctions: None,
        traffic: None,
        aero: None,
        projection: None,
    }
}

fn line(kind: ObstacleKind, a: [f32; 2], b: [f32; 2]) -> LineObstacle {
    LineObstacle {
        kind,
        flags: 0,
        height_m: 1.4,
        points: vec![a, b],
    }
}

/// The build's last check of the road rules on `pkg` in `mode`.
fn gate(pkg: &WorldPackage, mode: Mode) -> StageCheck {
    let mut r = LintReport {
        keep_all: true,
        ..Default::default()
    };
    crate::road_rules_cmd::check(pkg, &mut r);
    check_report("package", pkg, &r, mode)
}

#[test]
fn a_plain_road_passes_the_gates() {
    let pkg = package(vec![main_road()], vec![]);
    for mode in [Mode::Fail, Mode::Strict] {
        let c = gate(&pkg, mode);
        assert!(c.failure.is_none(), "{:?}", c.failure);
        assert!(c.counts.is_empty(), "{:?}", c.counts);
    }
    // A fence beside the sidewalk and a gate across: no barrier of R10's.
    let pkg = package(
        vec![main_road()],
        vec![
            line(ObstacleKind::Fence, [150.0, 507.0], [250.0, 507.0]),
            line(ObstacleKind::GateLine, [260.0, 480.0], [260.0, 520.0]),
        ],
    );
    let c = gate(&pkg, Mode::Fail);
    assert!(c.failure.is_none(), "{:?}", c.failure);
}

#[test]
#[ignore = "kerbs and sidewalks off until W2d (spec 4.8.10)"]
fn a_barrier_on_the_road_or_the_sidewalk_fails_the_build() {
    // A hedge across the road (and its sidewalks).
    let pkg = package(
        vec![main_road()],
        vec![line(ObstacleKind::Hedge, [200.0, 480.0], [200.0, 520.0])],
    );
    let c = gate(&pkg, Mode::Fail);
    let (class, text) = c.failure.expect("I23 fails the build");
    assert!(class.starts_with("barrier_on_"), "{class}");
    assert!(text.starts_with("I23"), "{text}");
    assert_eq!(c.counts.get("barrier_on_road"), Some(&1), "{:?}", c.counts);
    // A fence along the middle of the sidewalk only.
    let pkg = package(
        vec![main_road()],
        vec![line(ObstacleKind::Fence, [350.0, 504.8], [380.0, 504.8])],
    );
    let c = gate(&pkg, Mode::Fail);
    assert_eq!(
        c.failure.as_ref().map(|f| f.0.as_str()),
        Some("barrier_on_sidewalk"),
        "{:?}",
        c.counts
    );
    // Reported, not failed, when the build only measures.
    assert!(gate(&pkg, Mode::Report).failure.is_none());
    // Cut at the kerb line (W2c (5)): the gate passes.
    let mut pkg = package(
        vec![main_road()],
        vec![
            line(ObstacleKind::Hedge, [200.0, 480.0], [200.0, 520.0]),
            line(ObstacleKind::Fence, [350.0, 504.8], [380.0, 504.8]),
        ],
    );
    ocw_render::barrier_cut::cut_package(&mut pkg);
    let c = gate(&pkg, Mode::Fail);
    assert!(c.failure.is_none(), "{:?}", c.failure);
}

/// Sidewalks off (spec 4.8.10 W2d, decision 2026-12-17): a hedge across
/// a street tagged with sidewalks still fails the build on the road (I23),
/// and cut at the road's edge it passes.
#[test]
fn sidewalks_off_a_barrier_on_the_road_still_fails_the_build() {
    let hedge = || vec![line(ObstacleKind::Hedge, [200.0, 480.0], [200.0, 520.0])];
    let pkg = package(vec![main_road()], hedge());
    let c = gate(&pkg, Mode::Fail);
    let (class, text) = c.failure.expect("I23 fails the build");
    assert_eq!(class, "barrier_on_road");
    assert!(text.starts_with("I23"), "{text}");
    let mut pkg = package(vec![main_road()], hedge());
    ocw_render::barrier_cut::cut_package(&mut pkg);
    assert!(gate(&pkg, Mode::Fail).failure.is_none());
}

#[test]
fn a_road_on_a_road_fails_the_build_the_open_rules_a_strict_one() {
    // Strips lying on each other (I18, I22 lines), a side street ending
    // 0.5 m above the road (I19), a zebra past its strip's end (I22),
    // kerbs and sidewalks of a crossing road on it (I20).
    let mut b = main_road();
    for p in &mut b.points {
        p[2] += 3.0;
    }
    let side = strip(
        vec![[300.0, 4.5, 530.0], [300.0, 0.5, 501.0]],
        5.0,
        RoadClass::Residential,
    );
    let mut zebra = strip(
        vec![[100.0, 0.0, 300.0], [400.0, 0.0, 300.0]],
        7.0,
        RoadClass::Secondary,
    );
    zebra.surface = RoadSurface::Asphalt;
    zebra.dress.crossings.push(Crossing {
        along_m: 0.5,
        kind: CrossingKind::Zebra,
        half: Half::Both,
    });
    let mut cross = strip(
        vec![[450.0, 0.0, 400.0], [450.0, 0.0, 600.0]],
        6.0,
        RoadClass::Residential,
    );
    cross.dress.sidewalk_m = [2.0, 2.0];
    let pkg = package(vec![main_road(), b, side, zebra, cross], vec![]);
    let c = gate(&pkg, Mode::Fail);
    // Roads on roads fail every build (v-next); nothing else here does.
    let (class, text) = c.failure.clone().expect("roads on roads");
    assert_eq!(class, "road_overlap", "{text}");
    for name in [
        "road_overlap",
        "end_step",
        "crossing_cut",
        "kerb_on_road",
        "sidewalk_on_road",
        "marking_on_foreign_road",
    ] {
        // Kerbs are off until W2d (spec 4.8.10): no kerb class measured.
        // Sidewalks with them (decision 2026-12-17): no sidewalk class.
        if (!ocw_world::road_dress::KERBS_ENABLED && name == "kerb_on_road")
            || (!ocw_world::road_dress::SIDEWALKS_ENABLED && name == "sidewalk_on_road")
        {
            assert!(c.counts.get(name).is_none_or(|n| *n == 0), "{:?}", c.counts);
            continue;
        }
        assert!(
            c.counts.get(name).is_some_and(|n| *n > 0),
            "{name}: {:?}",
            c.counts
        );
    }
    // Every other class found is an open one.
    for key in ROAD_RULES_OPEN {
        assert!(classify(key).is_some(), "{key}");
    }
    let c = gate(&pkg, Mode::Strict);
    assert!(c.failure.is_some());
}
