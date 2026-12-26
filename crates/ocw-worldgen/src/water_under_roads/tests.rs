use std::collections::BTreeMap;

use ocw_world::landuse::{LandClass, LandUse, LandUseTile};
use ocw_world::package::{Tile, TileKey};
use ocw_world::water_lines::WaterLines;

use super::*;

const SIZE: f32 = 100.0;
const N: u32 = 21;

/// Two flat tiles side by side, 5 m grid, the ground at 400 m.
fn world() -> WorldPackage {
    let tile = |x| {
        let key = TileKey { x, z: 0 };
        let heights = vec![400.0; (N * N) as usize];
        (
            key,
            Tile {
                key,
                heights,
                roads: Vec::new(),
            },
        )
    };
    WorldPackage {
        name: "t".into(),
        origin: (47.0, 9.0),
        projection: None,
        tile_size_m: SIZE,
        samples: N,
        tiles: [tile(0), tile(1)].into(),
        graph: None,
        landuse: None,
        buildings: None,
        bridges: None,
        routes: Vec::new(),
        region: None,
        time_zone: None,
        look: Default::default(),
        obstacles: None,
        places: None,
        junctions: None,
        traffic: None,
        aero: None,
    }
}

/// A road along z at `x0` ± 3 m, its surface at `y`.
fn road(x0: f64, y: f64) -> Vec<[f64; 3]> {
    (0..=24)
        .flat_map(|i| {
            (0..=400).map(move |k| [x0 - 3.0 + f64::from(i) * 0.25, y, f64::from(k) * 0.25])
        })
        .collect()
}

fn stream(width: f32, level: f32) -> WaterLine {
    WaterLine {
        width_m: width,
        points: (0..=20)
            .map(|i| [i as f32 * 5.0, level, 50.0, width])
            .collect(),
    }
}

fn with_stream(l: WaterLine) -> WorldPackage {
    let mut pkg = world();
    pkg.look.water_lines = Some(WaterLines::from_lines(&[l], f64::from(SIZE)));
    pkg
}

fn pieces(pkg: &WorldPackage) -> Vec<WaterLine> {
    lines(pkg).cloned().collect()
}

/// A lake 40 cm over a road on its bank, across a tile border: the water
/// lies under the road everywhere, is level again one cell further, and
/// both tiles keep one height on their border.
#[test]
fn a_lake_gives_way_to_the_road_beside_it() {
    let mut pkg = world();
    let tiles = [0, 1].map(|x| {
        (
            TileKey { x, z: 0 },
            LandUseTile {
                classes: vec![LandClass::Water; 4],
                water: (0..N * N).map(|i| (i, 400.4)).collect(),
            },
        )
    });
    pkg.landuse = Some(LandUse {
        cells: 2,
        tiles: BTreeMap::from(tiles),
    });
    let roads = road(100.0, 400.0);
    assert!(grid_water_over(&pkg, roads[0]));
    let st = lower_water_under_roads(&mut pkg, &roads);
    assert!(
        st.violations > 0 && st.max_lowered_m < 0.6 && st.left_out.is_empty(),
        "{st:?}"
    );
    for p in &roads {
        assert!(!grid_water_over(&pkg, [p[0], p[1] + 2e-3, p[2]]), "{p:?}");
    }
    for k in 0..i64::from(N) - 1 {
        // A cell beside the road the lake keeps its level.
        for i in [0, 18, 22, 39] {
            let l = water_level(&pkg, i, k).unwrap();
            assert!((l - 400.4).abs() < 1e-3, "{i} {k}: {l}");
        }
        let lu = pkg.landuse.as_ref().unwrap();
        let of = |x, i| {
            lu.tiles[&TileKey { x, z: 0 }]
                .water_level((k * i64::from(N) + i) as u32)
                .unwrap()
        };
        assert_eq!(of(0, i64::from(N) - 1), of(1, 0));
    }
    // Water under the road (a bridge) stays.
    let before = pkg.landuse.clone();
    let st = lower_water_under_roads(&mut pkg, &road(50.0, 403.0));
    assert_eq!((st.violations, pkg.landuse), (0, before));
}

/// A stream draped on the ground crosses a road: a culvert, the ribbon
/// ends beside the road and goes on behind it.
#[test]
fn a_stream_ends_at_the_road_and_goes_on_behind_it() {
    let mut pkg = with_stream(stream(3.0, 395.0));
    let roads = road(52.0, 400.05);
    let near = StreamCells::new(&pkg);
    assert!(roads.iter().any(|p| near.holds(*p)) && !near.holds([52.0, 400.0, 70.0]));
    let st = cut_streams_at_roads(&mut pkg, &roads);
    assert_eq!(st.cuts, 1, "{st:?}");
    let l = pieces(&pkg);
    assert_eq!(l.len(), 2);
    let end = l[0].points.last().unwrap()[0];
    let start = l[1].points[0][0];
    assert!((47.0..=49.0 - 0.3).contains(&end), "{end}");
    assert!((55.3..=57.0).contains(&start), "{start}");
    assert_eq!(l[0].points[0], [0.0, 395.0, 50.0, 3.0]);
    // A second look finds nothing left.
    assert_eq!(cut_streams_at_roads(&mut pkg, &roads), Default::default());
    assert_eq!(pieces(&pkg), l);
}

#[test]
fn a_stream_under_a_bridge_stays_whole() {
    let mut pkg = with_stream(stream(3.0, 395.0));
    let before = pieces(&pkg);
    let st = cut_streams_at_roads(&mut pkg, &road(52.0, 402.0));
    assert_eq!((st, pieces(&pkg)), (Default::default(), before));
}

/// A river 12 m wide with a road along its bank, 2 m inside its width: it
/// flows on, as wide as the room beside the road.
#[test]
fn a_river_is_narrowed_beside_a_road_on_its_bank() {
    let mut pkg = with_stream(stream(12.0, 400.5));
    let roads: Vec<[f64; 3]> = (0..=400)
        .flat_map(|i| {
            (0..=20).map(move |k| [f64::from(i) * 0.25, 400.0, 54.0 + f64::from(k) * 0.25])
        })
        .collect();
    let st = cut_streams_at_roads(&mut pkg, &roads);
    assert_eq!(st.cuts, 0, "{st:?}");
    assert!((st.narrowed_m - 100.0).abs() < 1.0, "{st:?}");
    for l in pieces(&pkg) {
        for p in &l.points {
            assert!((5.0..=7.5).contains(&p[3]), "{p:?}");
        }
    }
}

/// A road along the last row of a lake's cells: the water is drawn up to
/// that grid line, though the cells beyond it have none (Tenerife,
/// 2026-12-26: way 50224797 at -380, 12805).
#[test]
fn a_road_on_a_lakes_last_grid_line_is_dry() {
    let mut pkg = world();
    // Water west of x = 50 only.
    let tile = LandUseTile {
        classes: vec![LandClass::Water; 4],
        water: (0..N * N)
            .filter(|i| i % N <= 10)
            .map(|i| (i, 400.4))
            .collect(),
    };
    pkg.landuse = Some(LandUse {
        cells: 2,
        tiles: [(TileKey { x: 0, z: 0 }, tile)].into(),
    });
    // On the line, and as near to it as the road's points are apart.
    for x in [50.0, 50.2] {
        let mut pkg = pkg.clone();
        assert!(grid_water_over(&pkg, [x, 400.0, 52.5]), "{x}");
        lower_water_under_roads(&mut pkg, &[[x, 400.0, 52.5]]);
        assert!(!grid_water_over(&pkg, [x, 400.002, 52.5]), "{x}");
    }
}

/// At the package's far edge the last grid line is held only by the tile
/// before it: a road there is settled as any other (Black Forest box,
/// 2026-12-26: way 56255366 at 1997.6, -1815.2, 6 cm of ground on it).
#[test]
fn ground_and_water_give_way_in_the_worlds_last_cell() {
    let mut pkg = world();
    pkg.landuse = Some(LandUse {
        cells: 2,
        tiles: [(
            TileKey { x: 1, z: 0 },
            LandUseTile {
                classes: vec![LandClass::Water; 4],
                water: (0..N * N).map(|i| (i, 400.4)).collect(),
            },
        )]
        .into(),
    });
    let p = [198.0, 399.0, 98.0];
    crate::clean::settle_terrain_under_surfaces(&mut pkg, 0.05, &[p]);
    assert!(pkg.surface_height(p[0], p[2]).unwrap() < 398.951);
    lower_water_under_roads(&mut pkg, &[p]);
    assert!(!grid_water_over(&pkg, [p[0], p[1] + 2e-3, p[2]]));
}

/// A pond on a slope, its one level 6 m over the path at its foot: it ends
/// before the path instead of bending down to it, and what stays is level
/// (Liechtenstein, 2026-12-26: -1057, -6967).
#[test]
fn a_pond_far_over_a_path_ends_before_it() {
    let mut pkg = world();
    pkg.landuse = Some(LandUse {
        cells: 2,
        tiles: [(
            TileKey { x: 0, z: 0 },
            LandUseTile {
                classes: vec![LandClass::Water; 4],
                water: (0..N * N).map(|i| (i, 406.0)).collect(),
            },
        )]
        .into(),
    });
    // The path climbs 1 in 5 along the pond.
    let mut roads = road(52.0, 400.0);
    for p in &mut roads {
        p[1] += p[2] * 0.05;
    }
    let st = lower_water_under_roads(&mut pkg, &roads);
    assert_eq!(st.lowered, 0, "{st:?}");
    assert!(st.left_out.len() >= 2 * N as usize && st.left_out[0].1 >= 6.0);
    assert!(roads.iter().all(|p| !grid_water_over(&pkg, *p)));
    let t = &pkg.landuse.as_ref().unwrap().tiles[&TileKey { x: 0, z: 0 }];
    assert!(t.water.iter().all(|w| w.1 == 406.0));
    for i in [0, 8, 13, 20] {
        assert!(t.water_level(i).is_some(), "{i}");
    }
}
