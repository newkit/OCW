//! No ground and no water on a road (spec 4.8.6 *Rule: nothing obstructs
//! the road*, stage 3), on real places cut out of the Liechtenstein build
//! of 2026-12-25 before the fix (`fixtures/*.txt`): their junctions and
//! squares made as the builder makes them, swept as both apps draw them.

use std::collections::BTreeMap;
use std::sync::Arc;

use ocw_render::road_rules::clear::{DRESS, TERRAIN, WATER, measure_clear};
use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
use ocw_world::landuse::{LandClass, LandUse, LandUseTile};
use ocw_world::package::{TileKey, WorldPackage};
use ocw_world::water_lines::{WaterLine, WaterLines};
use ocw_worldgen::road_places;

use crate::settle_under_drawn_roads;

const KEY: TileKey = TileKey { x: 0, z: 0 };
const N: usize = 201;

fn class(s: &str) -> RoadClass {
    use RoadClass::*;
    [
        Trunk,
        Primary,
        Secondary,
        Tertiary,
        Unclassified,
        Residential,
        Service,
        Track,
        Cycleway,
        Path,
    ]
    .into_iter()
    .find(|c| format!("{c:?}") == s)
    .expect("a road class")
}

fn numbers<T: std::str::FromStr>(s: &str) -> Vec<T> {
    s.split_whitespace()
        .map(|x| x.parse().ok().expect("a number"))
        .collect()
}

/// The world of a cut-out: its middle at (500, 500) of one tile, the ground
/// outside the window far below.
fn cut_out(text: &str) -> WorldPackage {
    let mut g = RoadGraph::default();
    let mut heights: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    let mut water: Vec<(u32, f32)> = Vec::new();
    let mut wet: Vec<usize> = Vec::new();
    let mut streams: Vec<WaterLine> = Vec::new();
    for l in text.lines() {
        let (tag, rest) = l.split_at(l.len().min(2));
        match tag.trim() {
            "v" => {
                let v: Vec<f64> = numbers(rest);
                g.vertices.push([v[0], v[1]]);
            }
            "e" => {
                let p: Vec<&str> = rest.split(';').collect();
                let h: Vec<&str> = p[0].split_whitespace().collect();
                let i = g.edges.len();
                g.edges.push(Edge {
                    id: EdgeId(i as u64 + 1),
                    from: VertexId(h[0].parse().expect("a vertex")),
                    to: VertexId(h[1].parse().expect("a vertex")),
                    points: numbers::<f64>(p[1]).as_chunks::<2>().0.to_vec(),
                    class: class(h[2]),
                    name: None,
                    width_m: h[3].parse().expect("a width"),
                    bridge: h[4] == "1",
                    tunnel: h[5] == "1",
                    dead_end_m: None,
                    boundary: false,
                    oneway: match h[6] {
                        "Forward" => Oneway::Forward,
                        "Backward" => Oneway::Backward,
                        _ => Oneway::No,
                    },
                    bike: Default::default(),
                    osm_way: h[7].parse().expect("a way"),
                    profile: numbers(p[2]),
                });
            }
            "h" => {
                let v: Vec<f64> = numbers(rest);
                let (k, i0) = (v[0] as usize, v[1] as usize);
                for (i, h) in v[2..].iter().enumerate() {
                    heights.insert((k, i0 + i), *h);
                }
            }
            "w" => {
                let v: Vec<f64> = numbers(rest);
                water.push(((v[1] as usize * N + v[0] as usize) as u32, v[2] as f32));
            }
            "c" => {
                let p: Vec<&str> = rest.split_whitespace().collect();
                let (k, i0): (usize, usize) = (
                    p[0].parse().expect("a row"),
                    p[1].parse().expect("a column"),
                );
                let row = p[2].bytes().enumerate().filter(|(_, c)| *c == b'1');
                wet.extend(row.map(|(i, _)| k * (N - 1) + i0 + i));
            }
            "s" => {
                let points = numbers::<f32>(rest).as_chunks::<4>().0.to_vec();
                streams.push(WaterLine {
                    width_m: points[0][3],
                    points,
                });
            }
            _ => {}
        }
    }
    let low = heights.values().fold(f64::INFINITY, |a, b| a.min(*b)) - 5.0;
    let ground = |x: f64, z: f64| {
        let q = ((z / 5.0).round() as usize, (x / 5.0).round() as usize);
        heights.get(&q).copied().unwrap_or(low)
    };
    let mut pkg = ocw_world::passages::fixture::package("Cut-out", g, &ground);
    if !water.is_empty() {
        let mut classes = vec![LandClass::default(); (N - 1) * (N - 1)];
        for c in wet {
            classes[c] = LandClass::Water;
        }
        water.sort_by_key(|w| w.0);
        pkg.landuse = Some(LandUse {
            cells: N as u32 - 1,
            tiles: BTreeMap::from([(KEY, LandUseTile { classes, water })]),
        });
    }
    if !streams.is_empty() {
        pkg.look.water_lines = Some(WaterLines::from_lines(&streams, 1000.0));
    }
    let g = pkg.graph.clone().expect("roads");
    let mut index = ocw_worldgen::junctions::junction_index(&g, true);
    index.places = road_places::places_of(&pkg, Arc::new(index.clone())).0;
    pkg.junctions =
        ocw_worldgen::junctions::junction_data_with(&pkg, Arc::new(index)).map(Arc::new);
    pkg
}

/// The area (m²) of a class on the roads.
fn area(pkg: &WorldPackage, key: &str) -> f64 {
    let r = measure_clear(pkg, None);
    r.findings
        .iter()
        .filter(|f| f.key == key)
        .map(|f| f64::from(f.value))
        .sum()
}

/// A step of the cut-out before and after the roads as drawn are settled.
fn before_and_after(text: &str, key: &str) -> (f64, WorldPackage) {
    let mut pkg = cut_out(text);
    let before = area(&pkg, key);
    settle_under_drawn_roads(&mut pkg);
    assert_eq!(area(&pkg, key), 0.0, "{key} after the settling");
    (before, pkg)
}

/// 47.10702 N 9.53270 E: the ground on a slope stood 21 – 23 cm above a
/// cobbled square, 1.5 m into it. The builder knew the strips and the
/// junction surfaces, not the square.
#[test]
fn the_ground_beside_a_square_stays_under_it() {
    let (before, pkg) = before_and_after(include_str!("fixtures/square.txt"), TERRAIN);
    assert!(before > 1.0, "{before} m²");
    // The server's and the prediction's ground is the one drawn: under the
    // square where the notch was.
    let pts =
        ocw_render::road_rules::drawn::points(&pkg, &|p| (p[0] - 500.0).hypot(p[2] - 500.0) < 6.0);
    assert!(pts.len() > 100);
    for p in pts {
        let h = pkg.surface_height(p[0], p[2]).expect("ground");
        assert!(h <= p[1] - 0.04, "{p:?}: {h}");
    }
}

/// 47.14681 N 9.53495 E: a 1.8 m path along a slope, its uphill edge under
/// the ground.
#[test]
fn the_ground_beside_a_narrow_path_stays_under_it() {
    let (before, _) = before_and_after(include_str!("fixtures/path.txt"), TERRAIN);
    assert!(before > 1.0, "{before} m²");
}

/// 47.10801 N 9.52233 E: the river's level stood 0.9 m over the cycleway
/// on its bank.
#[test]
fn a_river_beside_a_road_stays_off_it() {
    let (before, _) = before_and_after(include_str!("fixtures/lake.txt"), WATER);
    assert!(before > 20.0, "{before} m²");
}

/// 47.16977 N 9.53306 E: a stream drawn across a path that has no bridge.
#[test]
fn a_stream_ends_at_a_path_without_a_bridge() {
    let (before, pkg) = before_and_after(include_str!("fixtures/stream.txt"), WATER);
    assert!(before > 1.0, "{before} m²");
    let lines = pkg.look.water_lines.expect("the stream goes on");
    assert!(lines.tiles[&KEY].len() >= 2, "on both sides");
}

/// 47.0791 N 9.5390 E: the bank of a hairpin's upper leg over the lower
/// one is the road's own dress, not the ground: the sweep finds it as such
/// (it saw nothing of it before: a road's own dress more than 2.2 m up was
/// left to the passages), and no terrain lies on the track.
#[test]
fn a_hairpins_bank_over_its_lower_leg_is_the_roads_dress() {
    let pkg = cut_out(include_str!("fixtures/hairpin.txt"));
    let dress = area(&pkg, DRESS);
    assert!(dress > 0.5, "{dress} m²");
    assert_eq!(area(&pkg, TERRAIN), 0.0);
}

/// A mound the tunnels' step raises beside a road after the settling
/// slopes over it.
#[test]
fn ground_raised_after_the_settling_is_laid_under_the_road_again() {
    let mut pkg = cut_out(include_str!("fixtures/path.txt"));
    settle_under_drawn_roads(&mut pkg);
    let p =
        ocw_render::road_rules::drawn::points(&pkg, &|p| (p[0] - 500.0).hypot(p[2] - 500.0) < 8.0)
            [0];
    let v = [p[0], p[2]].map(|x| (x / 5.0).round() as usize);
    pkg.tiles.get_mut(&KEY).expect("the tile").heights[v[1] * N + v[0]] += 4.0;
    assert!(area(&pkg, TERRAIN) > 0.0);
    settle_under_drawn_roads(&mut pkg);
    assert_eq!(area(&pkg, TERRAIN), 0.0);
}
