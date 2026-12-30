use std::collections::BTreeMap;

use ocw_world::buildings::{Building, BuildingKind, Roof};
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
    let st = levels_under_roads(&mut pkg, &roads);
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
    let st = levels_under_roads(&mut pkg, &road(50.0, 403.0));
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
        levels_under_roads(&mut pkg, &[[x, 400.0, 52.5]]);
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
    levels_under_roads(&mut pkg, &[p]);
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
    let st = levels_under_roads(&mut pkg, &roads);
    assert_eq!(st.lowered, 0, "{st:?}");
    assert!(st.left_out.len() >= 2 * N as usize && st.left_out[0].over_m >= 6.0);
    assert!(roads.iter().all(|p| !grid_water_over(&pkg, *p)));
    let t = &pkg.landuse.as_ref().unwrap().tiles[&TileKey { x: 0, z: 0 }];
    assert!(t.water.iter().all(|w| w.1 == 406.0));
    for i in [0, 8, 13, 20] {
        assert!(t.water_level(i).is_some(), "{i}");
    }
}

/// A pond 5.5 m over a path at its foot (Liechtenstein, 2026-12-26): the
/// water was taken away vertex by vertex, ended in steps of whole cells as a
/// sheet in the air, and the ground stayed blue. Now a bank stands between:
/// where the shore is, the ground crosses the water inside the cells, and
/// the shore keeps its distance from the path, which runs askew to the grid.
#[test]
fn water_too_high_beside_a_road_ends_at_a_bank_along_it() {
    let mut pkg = world();
    let n = N as usize;
    // The path from (20, 0) to (60, 100), the pond to its right at 405.5 m.
    let off = |x: f64, z: f64| (x - 20.0 - 0.4 * z) / 1.16f64.sqrt();
    let tiles = [0, 1].map(|x| {
        let key = TileKey { x, z: 0 };
        let at = |i: usize| {
            let x = f64::from(x) * 100.0 + (i % n) as f64 * 5.0;
            (x, (i / n) as f64 * 5.0)
        };
        for (i, h) in (pkg.tiles.get_mut(&key).unwrap().heights.iter_mut()).enumerate() {
            let (x, z) = at(i);
            if off(x, z) > 2.0 {
                *h = 404.5;
            }
        }
        let water = (0..n * n)
            .filter(|&i| off(at(i).0, at(i).1) > 2.0)
            .map(|i| (i as u32, 405.5))
            .collect();
        // Cells of 5 m, the pond's coloured as water.
        let classes = (0..20 * 20)
            .map(|c| {
                let p = [
                    f64::from(x) * 100.0 + (c % 20) as f64 * 5.0 + 2.5,
                    (c / 20) as f64 * 5.0 + 2.5,
                ];
                if off(p[0], p[1]) > 2.0 {
                    LandClass::Water
                } else {
                    LandClass::Meadow
                }
            })
            .collect();
        (key, LandUseTile { classes, water })
    });
    pkg.landuse = Some(LandUse {
        cells: 20,
        tiles: BTreeMap::from(tiles),
    });
    let mut roads: Vec<[f64; 3]> = Vec::new();
    for k in 0..=430 {
        for l in -4..=4 {
            let (s, l) = (f64::from(k) * 0.25, f64::from(l) * 0.25 + 1.5);
            let d = [0.4 / 1.16f64.sqrt(), 1.0 / 1.16f64.sqrt()];
            roads.push([20.0 + d[0] * s + d[1] * l, 400.05, d[1] * s - d[0] * l]);
        }
    }
    let st = levels_under_roads(&mut pkg, &roads);
    assert!(!st.left_out.is_empty() && st.left_out[0].level_m == 405.5);
    let b = bank_beside_roads(&mut pkg, &st.left_out, &roads);
    assert!(b.raised > 0 && b.recoloured > 0, "{b:?}");
    // Along each row the drawn water: from a shore inside a cell on, never a
    // sheet's edge over lower ground.
    let depth = |x: f64, z: f64| -> Option<f64> {
        let v = [x, z].map(|a| (a / 5.0).floor() as i64);
        let l = [(0, 0), (1, 0), (0, 1), (1, 1)]
            .iter()
            .map(|(i, k)| water_level(&pkg, v[0] + i, v[1] + k))
            .collect::<Option<Vec<_>>>()?;
        Some(l[0] - pkg.surface_height(x, z)?)
    };
    let mut shores = Vec::new();
    for k in 40..=160 {
        let z = f64::from(k) * 0.5 + 0.01;
        let mut before = None::<f64>;
        for i in 0..800 {
            let x = f64::from(i) * 0.2 + 0.01;
            let d = depth(x, z);
            if let Some(d) = d
                && d > 0.0
            {
                // The water begins where the ground goes under it.
                assert!(
                    before.is_some_and(|b| b > -0.4),
                    "a sheet's edge at {x},{z}"
                );
                assert!(d < 0.4);
                shores.push(off(x, z));
                break;
            }
            before = d;
        }
    }
    assert_eq!(shores.len(), 121);
    let (lo, hi) = (
        shores.iter().copied().fold(f64::INFINITY, f64::min),
        shores.iter().copied().fold(0.0, f64::max),
    );
    assert!(
        lo > 10.0 && hi - lo < 2.0,
        "the shore {lo:.1} - {hi:.1} m off the path"
    );
    // No blue ground without water.
    let lu = pkg.landuse.as_ref().unwrap();
    for c in 0..20 * 20usize {
        let p = [(c % 20) as f64 * 5.0 + 2.5, (c / 20) as f64 * 5.0 + 2.5];
        if lu.tiles[&TileKey { x: 0, z: 0 }].classes[c] == LandClass::Water {
            assert!(depth(p[0], p[1]).is_some_and(|d| d > -0.1), "blue at {p:?}");
        }
    }
    for p in &roads {
        assert!(!grid_water_over(&pkg, [p[0], p[1] + 2e-3, p[2]]), "{p:?}");
    }
}

/// The reservoir at Grau Roig (Andorra, 2026-12-27): one level mapped over
/// ground that falls 1 in 4 away from it ended as a sheet in the air, in
/// steps of whole cells. It ends at ground now, along no straight steps, and
/// keeps off the road and the house beside it.
#[test]
fn water_over_a_slope_ends_at_a_shore() {
    let n = N as usize;
    let key = TileKey { x: 0, z: 0 };
    let mut pkg = world();
    let at = |i: usize| ((i % n) as f64 * 5.0, (i / n) as f64 * 5.0);
    let h = |x: f64| 406.0 - x * 0.04;
    for (i, y) in (pkg.tiles.get_mut(&key).unwrap().heights.iter_mut()).enumerate() {
        *y = h(at(i).0) as f32;
    }
    // A round pond of 25 m at 405 m, 1.8 m over the ground at its low side.
    let inside = |x: f64, z: f64| (x - 50.0).hypot(z - 50.0) < 25.0;
    let water = (0..n * n)
        .filter(|&i| inside(at(i).0, at(i).1))
        .map(|i| (i as u32, 405.0))
        .collect();
    let classes = (0..20 * 20)
        .map(|c| {
            let wet = inside((c % 20) as f64 * 5.0 + 2.5, (c / 20) as f64 * 5.0 + 2.5);
            if wet {
                LandClass::Water
            } else {
                LandClass::Meadow
            }
        })
        .collect();
    pkg.landuse = Some(LandUse {
        cells: 20,
        tiles: [(key, LandUseTile { classes, water })].into(),
    });
    let mut plain = pkg.clone();
    let none = |_: &WorldPackage, _: &[LeftOut]| Vec::new();
    let st = close_shores(&mut plain, &mut Shores::default(), &none);
    assert!(
        st.floating > 10 && st.left == 0 && st.dry.is_empty(),
        "{st:?}"
    );
    assert!(st.raised > st.floating && st.max_raised_m <= SHORE_MAX_M);
    assert!(floating_shores(&plain).is_empty());
    // Where water and ground meet along each row: between the grid's lines,
    // at a different place from row to row.
    let ends: Vec<f64> = (12..=18)
        .map(|k| {
            let z = f64::from(k) * 5.0 / 2.0 + 12.5;
            let wet = |x: f64| {
                Under::at(x, z, 5.0, plain.surface_height(x, z).unwrap(), &|i, k| {
                    water_level(&plain, i, k)
                })
                .is_some()
            };
            (0..400)
                .map(|s| f64::from(s) * 0.2 + 15.0)
                .filter(|x| wet(*x))
                .fold(0.0, f64::max)
        })
        .collect();
    let on_grid = |x: &&f64| (*x / 5.0 - (*x / 5.0).round()).abs() < 0.06;
    assert!(ends.iter().filter(on_grid).count() <= 2, "{ends:?}");
    // Brought down again by a step after it: raised once only, then the pond
    // comes down or dries up, and the water spreads no further
    // (Liechtenstein, 2026-12-28, -2900, 4190: 13 m outside the mapped pond).
    let mut tried = Shores::default();
    let mut again = pkg.clone();
    let points = |w: &WorldPackage| w.landuse.as_ref().unwrap().tiles[&key].water.len();
    close_shores(&mut again, &mut tried, &none);
    let first = points(&again);
    again.tiles = pkg.tiles.clone();
    let st = close_shores(&mut again, &mut tried, &none);
    assert!(
        st.left == 0 && st.raised == 0 && st.ponds + st.dry.len() > 0,
        "{st:?}"
    );
    assert!(points(&again) <= first);
    // A road a little lower beside it and a house: it comes down, no ground.
    let line: Vec<[f64; 3]> = (0..=99)
        .map(|z| [74.0, h(74.0) + 0.1, f64::from(z)])
        .collect();
    let house = Building {
        outline: vec![[48.0, 70.0], [58.0, 70.0], [58.0, 80.0], [48.0, 80.0]],
        kind: BuildingKind::House,
        holes: Vec::new(),
        base_y: 402.0,
        eave_y: 409.0,
        roof: Roof::Flat,
        tags: Default::default(),
        parts: Default::default(),
    };
    pkg.buildings = Some([(key, vec![house])].into());
    let before = pkg.clone();
    let st = close_shores(&mut pkg, &mut Shores::default(), &|_, _| line.clone());
    assert!(st.ponds > 0 && st.left == 0 && st.recoloured > 0, "{st:?}");
    // (Some centimetres over the road between two points: the build looks at
    // the roads again after each round.)
    let low = levels_under_roads(&mut pkg, &line);
    assert!(
        low.max_lowered_m < 0.15 && low.left_out.is_empty(),
        "{low:?}"
    );
    assert!(2 * showing(&pkg) > showing(&plain));
    for p in &line {
        let g = |w: &WorldPackage| w.surface_height(p[0], p[2]).unwrap();
        assert!(
            (-0.095..0.25).contains(&(g(&before) - g(&pkg))),
            "{p:?} {} {}",
            g(&before),
            g(&pkg)
        );
        assert!(!grid_water_over(&pkg, *p));
    }
    let g = |w: &WorldPackage| w.surface_height(53.0, 74.0).unwrap();
    assert_eq!(g(&pkg), g(&before));
}

/// A river whose levels stand 5 m over its bed must not dry up from the
/// edge inwards as a small pond on a slope does, also not under the roof of
/// a covered bridge (Liechtenstein, 2026-12-27: the Rhine at -3193, 2989).
#[test]
fn a_big_water_keeps_its_water_where_its_edge_is_high() {
    let key = TileKey { x: 0, z: 0 };
    let left = |side: u32, level: f32| {
        let mut pkg = world();
        let water = (0..N * N)
            .filter(|i| i % N < side && i / N < side)
            .map(|i| (i, level))
            .collect();
        pkg.landuse = Some(LandUse {
            cells: 2,
            tiles: [(
                key,
                LandUseTile {
                    classes: vec![LandClass::Water; 4],
                    water,
                },
            )]
            .into(),
        });
        let roof = Building {
            kind: BuildingKind::Other,
            outline: vec![[10.0, 0.0], [20.0, 0.0], [20.0, 100.0], [10.0, 100.0]],
            holes: Vec::new(),
            base_y: 400.0,
            eave_y: 409.0,
            roof: Roof::Flat,
            tags: Default::default(),
            parts: Default::default(),
        };
        pkg.buildings = Some([(key, vec![roof])].into());
        let st = close_shores(&mut pkg, &mut Shores::default(), &|_, _| Vec::new());
        assert!(st.floating > 0 && st.left == 0, "{st:?}");
        pkg.landuse.unwrap().tiles[&key].water.len()
    };
    assert!(left(20, 405.0) >= 400);
    // (No cell with four corners is left: nothing is drawn.)
    assert!(left(8, 409.0) < 4);
}

/// A park pond with a footpath round it 0.2 m over the water (Vaduz,
/// 2026-12-27, -2522, 2717): the shore stays under the path, the pond full.
#[test]
fn a_pond_with_a_path_just_over_it_stays() {
    let key = TileKey { x: 0, z: 0 };
    let mut pkg = world();
    let wet = |i: u32| (6..15).contains(&(i % N)) && (6..15).contains(&(i / N));
    let water: Vec<_> = (0..N * N).filter(|i| wet(*i)).map(|i| (i, 401.0)).collect();
    let n = water.len();
    pkg.landuse = Some(LandUse {
        cells: 2,
        tiles: [(
            key,
            LandUseTile {
                classes: vec![LandClass::Meadow; 4],
                water,
            },
        )]
        .into(),
    });
    // (Also with the path as high as the water.)
    let path = road(76.0, 401.0);
    let mut low = pkg.clone();
    let st = close_shores(&mut low, &mut Shores::default(), &|_, _| path.clone());
    assert!(st.left == 0 && st.dry.is_empty(), "{st:?}");
    let t = &low.landuse.as_ref().unwrap().tiles[&key];
    for w in t.water.iter().filter(|w| !wet(w.0)) {
        let h = low.tiles[&key].heights[w.0 as usize];
        assert!(w.1 < h + 0.05, "water on land: {w:?} over {h}");
    }
    let path = road(76.0, 401.2);
    let st = close_shores(&mut pkg, &mut Shores::default(), &|_, _| path.clone());
    assert!(st.left == 0 && st.dry.is_empty(), "{st:?}");
    assert!(pkg.landuse.as_ref().unwrap().tiles[&key].water.len() >= n);
    // The water shows over the whole pond, not only at its middle.
    for (x, z) in [(32.0, 32.0), (50.0, 32.0), (68.0, 68.0), (50.0, 50.0)] {
        let g = pkg.surface_height(x, z).unwrap();
        assert!(g < 401.0 - 0.1, "{x} {z}: {g}");
    }
    for p in &path {
        assert!(
            pkg.surface_height(p[0], p[2].min(99.9)).unwrap() < p[1],
            "{p:?}"
        );
    }
}

/// A park pond in Vaduz (2026-12-27, -2522, 2717): its bed was filled up to
/// the water, which showed in patches; it gets a bed again, but not under
/// the path beside it.
#[test]
fn a_pond_without_a_bed_gets_one_but_not_under_a_road() {
    let key = TileKey { x: 0, z: 0 };
    let mut pkg = world();
    // The whole tile is water at the ground's height.
    pkg.landuse = Some(LandUse {
        cells: 20,
        tiles: [(
            key,
            LandUseTile {
                classes: vec![LandClass::Water; 400],
                water: (0..N * N).map(|i| (i, 400.0)).collect(),
            },
        )]
        .into(),
    });
    let path = road(50.0, 400.1);
    let st = close_shores(&mut pkg, &mut Shores::default(), &|_, _| path.clone());
    assert!(st.deepened > 200, "{st:?}");
    let h = |x: f64| pkg.surface_height(x, 50.0).unwrap();
    assert!(h(20.0) <= 400.0 - BED_UNDER_M && h(80.0) <= 400.0 - BED_UNDER_M);
    assert!((47..=53).all(|x| h(f64::from(x)) == 400.0));
}

/// A tank whose level stands 9 m over the road at its foot (Tenerife,
/// 2026-12-28): no mound that high between them, the water goes instead.
#[test]
fn no_bank_is_a_mound() {
    let key = TileKey { x: 0, z: 0 };
    let mut pkg = world();
    let water = (0..N * N)
        .filter(|i| i % N >= 11)
        .map(|i| (i, 409.0))
        .collect();
    pkg.landuse = Some(LandUse {
        cells: 2,
        tiles: [(
            key,
            LandUseTile {
                classes: vec![LandClass::Water; 4],
                water,
            },
        )]
        .into(),
    });
    let path = road(52.0, 400.05);
    let st = levels_under_roads(&mut pkg, &path);
    assert!(!st.left_out.is_empty());
    let b = bank_beside_roads(&mut pkg, &st.left_out, &path);
    assert_eq!(b.raised, 0, "{b:?}");
    let s = close_shores(&mut pkg, &mut Shores::default(), &|_, _| path.clone());
    assert!(s.left == 0 && s.max_raised_m <= SHORE_MAX_M, "{s:?}");
}

/// One tile with a round water of `r` metres at its middle `up` over the
/// ground, coloured as water, its bed a metre deep.
fn pond(r: f64, up: f64) -> WorldPackage {
    let key = TileKey { x: 0, z: 0 };
    let n = N as usize;
    let mut pkg = world();
    let inside = |x: f64, z: f64| (x - 50.0).hypot(z - 50.0) < r;
    let at = |i: usize| ((i % n) as f64 * 5.0, (i / n) as f64 * 5.0);
    let wet = |i: &usize| inside(at(*i).0, at(*i).1);
    for i in (0..n * n).filter(wet) {
        pkg.tiles.get_mut(&key).unwrap().heights[i] = (399.0 + up) as f32;
    }
    let water = (0..n * n).filter(wet);
    let water = water.map(|i| (i as u32, (400.0 + up) as f32)).collect();
    let classes = (0..400)
        .map(
            |c| match inside((c % 20) as f64 * 5.0 + 2.5, (c / 20) as f64 * 5.0 + 2.5) {
                true => LandClass::Water,
                false => LandClass::Meadow,
            },
        )
        .collect();
    pkg.landuse = Some(LandUse {
        cells: 20,
        tiles: [(key, LandUseTile { classes, water })].into(),
    });
    pkg
}

/// How many places of the drawn water show, looked at every metre.
fn showing(pkg: &WorldPackage) -> usize {
    let wet = |x: f64, z: f64| {
        let g = pkg.surface_height(x, z).unwrap();
        Under::at(x, z, 5.0, g, &|i, k| water_level(pkg, i, k)).is_some()
    };
    (0..100)
        .flat_map(|x| (0..100).map(move |z| (f64::from(x) + 0.5, f64::from(z) + 0.5)))
        .filter(|p| wet(p.0, p.1))
        .count()
}

/// A tank with a road beside it 1.5 m lower than its level (Tenerife,
/// 2026-12-28, 15438, -12318: 675 m² became 75): point by point it dried up
/// from the edge. It comes down under the road as a whole and stays.
#[test]
fn a_pond_comes_down_before_it_dries_up() {
    let mut pkg = pond(16.0, 1.5);
    let path = road(70.0, 400.05);
    let before = showing(&pkg);
    let st = close_shores(&mut pkg, &mut Shores::default(), &|_, _| path.clone());
    assert!(st.ponds >= 1 && st.left == 0, "{st:?}");
    let now = showing(&pkg);
    assert!(3 * now > 2 * before, "{before} -> {now} m² ({st:?})");
    let t = &pkg.landuse.as_ref().unwrap().tiles[&TileKey { x: 0, z: 0 }];
    let highest = t.water.iter().map(|w| w.1).fold(0.0, f32::max);
    assert!(highest > 398.4 && highest < 401.4, "{highest}");
    // The road over it: brought down as well.
    let mut pkg = pond(16.0, 1.5);
    let path = road(63.0, 400.05);
    let st = lower_water_under_roads(&mut pkg, &path, &mut Shores::default(), &|_, _| {
        path.clone()
    });
    assert_eq!((st.ponds, st.left_out.len()), (1, 0), "{st:?}");
    assert!(path.iter().all(|p| !grid_water_over(&pkg, *p)));
}

/// What dries up leaves no hollow, but the ground filled in rises over no
/// road beside it; a second fill does nothing.
#[test]
fn a_dried_bed_is_filled_but_not_over_a_road() {
    let mut pkg = pond(16.0, 0.0);
    let path = road(50.0, 399.6);
    let mut mem = Shores::default();
    mem.note_beds(&pkg);
    let t = (pkg.landuse.as_mut().unwrap().tiles).get_mut(&TileKey { x: 0, z: 0 });
    t.unwrap().water.clear();
    let st = fill_dried(&mut pkg, &mut mem, &|_, _| path.clone());
    assert!(st.raised > 20 && st.max_raised_m > 0.8, "{st:?}");
    let h = |x: f64| pkg.surface_height(x, 50.0).unwrap();
    assert!((399.4..399.56).contains(&h(50.0)), "{}", h(50.0));
    assert!(
        (path.iter().filter(|p| (p[2] - 50.0).abs() < 11.0))
            .all(|p| pkg.surface_height(p[0], p[2]).unwrap() < p[1])
    );
    assert!(h(38.0) > 399.6, "{}", h(38.0));
    let again = fill_dried(&mut pkg, &mut mem, &|_, _| path.clone());
    assert_eq!(again, FillStats::default());
}

/// Beside a house what dries up is filled by half a metre at most: its walls
/// and doors stand on the ground as it was.
#[test]
fn a_dried_bed_rises_little_beside_a_house() {
    let key = TileKey { x: 0, z: 0 };
    let filled = |houses: Vec<Building>| {
        let mut pkg = pond(16.0, 0.0);
        pkg.buildings = Some([(key, houses)].into());
        let mut mem = Shores::default();
        mem.note_beds(&pkg);
        let lu = pkg.landuse.as_mut().unwrap();
        lu.tiles.get_mut(&key).unwrap().water.clear();
        let st = fill_dried(&mut pkg, &mut mem, &|_, _| Vec::new());
        assert!(st.raised > 20, "{st:?}");
        move |x: f64, z: f64| pkg.surface_height(x, z).unwrap()
    };
    let house = Building {
        outline: vec![[48.0, 48.0], [58.0, 48.0], [58.0, 58.0], [48.0, 58.0]],
        kind: BuildingKind::House,
        holes: Vec::new(),
        base_y: 399.0,
        eave_y: 405.0,
        roof: Roof::Flat,
        tags: Default::default(),
        parts: Default::default(),
    };
    let (alone, beside) = (filled(Vec::new()), filled(vec![house]));
    assert!(alone(50.0, 50.0) > 399.9, "{}", alone(50.0, 50.0));
    for (x, z) in [(50.0, 50.0), (55.0, 50.0), (50.0, 55.0), (55.0, 55.0)] {
        let h = beside(x, z);
        assert!((399.3..399.51).contains(&h), "{x}, {z}: {h}");
    }
    assert!(beside(38.0, 50.0) > 399.6, "{}", beside(38.0, 50.0));
}

/// A tank far over the road does not sink into a pit, and one corner over a
/// path is no reason to bring a big pond down.
#[test]
fn a_pond_sinks_no_further_than_it_is_worth() {
    let far = road(70.0, 391.0);
    let mut pkg = pond(16.0, 1.5);
    let mut mem = Shores::default();
    for _ in 0..4 {
        close_shores(&mut pkg, &mut mem, &|_, _| far.clone());
    }
    let lowest = |p: &WorldPackage| {
        let h = &p.tiles[&TileKey { x: 0, z: 0 }].heights;
        h.iter().copied().fold(f32::INFINITY, f32::min)
    };
    assert!(f64::from(lowest(&pkg)) >= 400.5 - FALL_M - 0.3);
    let mut pkg = pond(40.0, 0.0);
    let v = pkg.landuse.as_ref().unwrap().tiles[&TileKey { x: 0, z: 0 }]
        .water
        .len();
    assert!(v > 150);
    let n = lower_ponds(
        &mut pkg,
        &[((10, 3), 2.5)],
        &mut Shores::default(),
        &|_, _| Vec::new(),
        true,
    );
    assert_eq!(n, 0);
}

/// A canal's level is not brought down for one place at its end.
#[test]
fn a_long_water_does_not_come_down() {
    let key = TileKey { x: 0, z: 0 };
    let mut pkg = world();
    let strip = |k: u32| (0..N).map(move |i| (k * N + i, 401.0f32));
    let water: Vec<_> = (9..=11).flat_map(strip).collect();
    let tiles = [0, 1].map(|x| {
        let water = water.clone();
        let classes = vec![LandClass::Water; 4];
        (TileKey { x, z: 0 }, LandUseTile { classes, water })
    });
    pkg.landuse = Some(LandUse {
        cells: 2,
        tiles: BTreeMap::from(tiles),
    });
    let high = [((0, 10), 1.0), ((1, 10), 1.0), ((2, 10), 1.0)];
    let look = |p: &mut WorldPackage| {
        lower_ponds(p, &high, &mut Shores::default(), &|_, _| Vec::new(), false)
    };
    assert_eq!(look(&mut pkg), 0);
    // As long as a tile only: it does.
    pkg.landuse
        .as_mut()
        .unwrap()
        .tiles
        .remove(&TileKey { x: 1, z: 0 });
    assert_eq!(look(&mut pkg), 1);
    assert!(water_level(&pkg, 5, 10).unwrap() < 400.0);
    let _ = key;
}

/// Ground coloured as water that shows none: a stream as wide as its cells
/// keeps its colour, a brook through them is its ribbon only (Liechtenstein's
/// canal, 2026-12-28: blue banks).
#[test]
fn a_wide_stream_keeps_its_colour_and_a_brooks_banks_do_not() {
    let blue = |width: f32| {
        let mut pkg = with_stream(stream(width, 400.0));
        let tile = |x| {
            let t = LandUseTile {
                classes: vec![LandClass::Water; 400],
                water: Vec::new(),
            };
            (TileKey { x, z: 0 }, t)
        };
        let mut lu = LandUse {
            cells: 20,
            tiles: [tile(0)].into(),
        };
        // (Some ground to take the colour from.)
        lu.tiles.values_mut().next().unwrap().classes[..20].fill(LandClass::Meadow);
        pkg.landuse = Some(lu);
        close_shores(&mut pkg, &mut Shores::default(), &|_, _| Vec::new());
        let c = &pkg.landuse.as_ref().unwrap().tiles[&TileKey { x: 0, z: 0 }].classes;
        c.iter().filter(|c| **c == LandClass::Water).count()
    };
    assert!(blue(12.0) >= 40, "{}", blue(12.0));
    assert_eq!(blue(1.0), 0);
}

/// The Valira in Andorra (2026-12-28, -6542, 4162): a river a metre deep with
/// a path beside it 25 cm lower than its level. No bank can rise over the
/// path, and the river dried up cell after cell, 1,750 of 2,200 m². Its level
/// dips beside the path instead.
#[test]
fn a_river_beside_a_lower_path_keeps_its_water() {
    let mut pkg = world();
    let near = TileKey { x: 0, z: 0 };
    let other = TileKey { x: 1, z: 0 };
    let n = N as usize;
    let mut t = pkg.tiles[&near].clone();
    for (i, h) in t.heights.iter_mut().enumerate() {
        *h = match i / n {
            8..=12 => 399.0,
            13.. => 399.7,
            _ => 401.0,
        };
    }
    pkg.tiles.insert(near, t.clone());
    pkg.tiles.insert(other, t);
    let water: Vec<(u32, f32)> = (8 * n..13 * n).map(|i| (i as u32, 400.0)).collect();
    let classes: Vec<LandClass> = (0..400)
        .map(|c| match c / 20 {
            8..=11 => LandClass::Water,
            _ => LandClass::Meadow,
        })
        .collect();
    let tile = LandUseTile { classes, water };
    pkg.landuse = Some(LandUse {
        cells: 20,
        tiles: [(near, tile.clone()), (other, tile)].into(),
    });
    let path: Vec<[f64; 3]> = (0..40)
        .map(|k| [80.0 + f64::from(k), 399.75, 66.0])
        .collect();
    let st = close_shores(&mut pkg, &mut Shores::default(), &|_, _| path.clone());
    let level = |i| water_level(&pkg, i, 10);
    let all: Vec<f64> = (0..=2 * (i64::from(N) - 1)).filter_map(level).collect();
    assert_eq!(all.len(), 2 * n - 1, "{st:?}");
    let low = all.iter().copied().fold(f64::INFINITY, f64::min);
    assert!(low < 399.95 && low > 400.0 - DIP_M - 0.1, "{low}");
    assert!(
        all.windows(2).all(|w| (w[0] - w[1]).abs() < 0.06),
        "{all:?}"
    );
    assert!(all[0] > low + 0.02, "{all:?}");
    assert!(path.iter().all(|p| !grid_water_over(&pkg, *p)));
}
