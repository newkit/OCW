//! Riding from a smaller way onto a bigger one's ground: the drawn height
//! all the way, and no jump.

use std::sync::Arc;

use super::*;
use crate::graph::{RoadClass, RoadGraph};
use crate::junction::fixtures::{Road, graph};
use crate::path::{RidePath, Segment};
use crate::track::Track;

/// A road along x (6 m wide, level at 20 m) and a track beside it that
/// leaves it at a slant: it runs `dz` m beside the road's centre up to
/// x = 0, then away; `dh` m above the road.
fn track_along_a_road(dz: f64, dh: f64) -> RoadGraph {
    let v = [
        [-100.0, 0.0],
        [100.0, 0.0],
        [-60.0, dz],
        [0.0, dz],
        [80.0, dz + 40.0],
    ];
    graph(
        &v,
        vec![
            Road::straight(&v, 0, 1, RoadClass::Residential, 6.0, |_| 20.0),
            Road::straight(&v, 2, 3, RoadClass::Track, 3.0, move |_| 20.0 + dh),
            Road::straight(&v, 3, 4, RoadClass::Track, 3.0, move |_| 20.0 + dh),
        ],
    )
}

#[test]
fn a_track_on_a_road_is_ridden_at_the_roads_height() {
    let n = RoadNetwork::new(track_along_a_road(1.0, 0.12));
    // On the road: the road's own height (the rider stands on what is
    // drawn, the road), the road's rider notices nothing.
    assert!(n.over_stretches(0).is_empty());
    assert_eq!(n.over_stretches(1).len(), 1);
    for s in [5.0, 20.0, 45.0] {
        let p = [-60.0 + s, 1.0];
        assert!((n.surface_height(1, s, p) - 20.0).abs() < 1e-9, "{s}");
    }
    assert!((n.surface_height(0, 60.0, [-40.0, 1.0]) - 20.0).abs() < 1e-9);
    // Far off the road: its own.
    assert!((n.surface_height(2, 60.0, [53.7, 27.8]) - 20.12).abs() < 1e-6);
}

#[test]
fn ways_above_each_other_are_no_one_ground() {
    let n = RoadNetwork::new(track_along_a_road(1.0, 0.8));
    assert!(n.over_stretches(1).is_empty());
    assert!((n.surface_height(1, 20.0, [-40.0, 1.0]) - 20.8).abs() < 1e-9);
}

/// The rider's own path from the road's ground out to the open and back:
/// centimetres at a time, never a step.
#[test]
fn nothing_jumps_where_the_track_leaves_the_road() {
    let n = Arc::new(RoadNetwork::new(track_along_a_road(1.0, 0.12)));
    let segs = [
        Segment::Edge {
            edge: 1,
            from_m: 0.0,
            to_m: 60.0,
        },
        Segment::Edge {
            edge: 2,
            from_m: 0.0,
            to_m: n.geometry(2).length(),
        },
    ];
    let p = RidePath::from_segments(n.clone(), &segs, 0.0, 0).unwrap();
    let (mut d, end) = (0.0, p.end_m().min(130.0));
    let mut last = p.sample(d).position[1];
    let (mut lo, mut hi) = (last, last);
    while d < end - 0.5 {
        d += 0.1;
        let h = p.sample(d).position[1];
        assert!((h - last).abs() < 0.012, "{d}: {last} -> {h}");
        (lo, hi) = (lo.min(h), hi.max(h));
        last = h;
    }
    assert!(
        (lo - 20.0).abs() < 1e-6 && (hi - 20.12).abs() < 1e-6,
        "{lo} {hi}"
    );
}

/// A track on a road's ground that parts from it in height: from level with
/// it to a metre above (or under) it and back, 4 % over 25 m. Where the two
/// are 0.3 m apart the road no longer holds the ground; the ridden height
/// does not jump there (Black Forest north, way 59294862 at (9342, -3002):
/// 29.8 cm within 5 cm of riding, the review of 2026-12-26).
#[test]
fn nothing_jumps_where_the_track_parts_from_the_road_in_height() {
    for sign in [1.0, -1.0] {
        let v = [[-100.0, 0.0], [100.0, 0.0], [-60.0, 1.0], [60.0, 1.0]];
        let up = move |s: f64| 20.0 + sign * 0.04 * (s - 30.0).clamp(0.0, 25.0);
        let back = move |s: f64| up(s) - sign * 0.04 * (s - 70.0).clamp(0.0, 25.0);
        let n = Arc::new(RoadNetwork::new(graph(
            &v,
            vec![
                Road::straight(&v, 0, 1, RoadClass::Residential, 6.0, |_| 20.0),
                Road::straight(&v, 2, 3, RoadClass::Track, 3.0, back),
            ],
        )));
        let segs = [Segment::Edge {
            edge: 1,
            from_m: 0.0,
            to_m: 120.0,
        }];
        // On the middle, and beside the road's edge (3 m) half on, half off.
        let own = |s: f64| n.geometry(1).point_at(s)[1];
        for aside in [0.0, 1.2] {
            let at = |s: f64| n.surface_height(1, s, [-60.0 + s, 1.0 + aside]);
            let mut last = at(2.0);
            for k in 41..2360 {
                let s = 0.05 * f64::from(k);
                let h = at(s);
                // (The two part by 2 mm in 5 cm.)
                assert!(
                    (h - last).abs() < 0.012,
                    "{sign} {aside} {s}: {last} -> {h}"
                );
                last = h;
            }
        }
        // The road's height where only the road is drawn (up to 0.3 m), its
        // own far apart.
        for s in [25.0, 34.0, 37.0] {
            assert!((at_middle(&n, s) - 20.0).abs() < 1e-9, "{s}");
        }
        assert!((at_middle(&n, 62.0) - own(62.0)).abs() < 1e-9);
        let p = RidePath::from_segments(n.clone(), &segs, 0.0, 0).unwrap();
        let mut last = p.sample(2.0).position[1];
        for k in 41..2360 {
            let h = p.sample(0.05 * f64::from(k)).position[1];
            assert!((h - last).abs() < 0.012, "{sign} {k}: {last} -> {h}");
            last = h;
        }
    }
}

fn at_middle(n: &RoadNetwork, s: f64) -> f64 {
    n.surface_height(1, s, [-60.0 + s, 1.0])
}

/// A track passing a junction's surface at its corners, 20 cm lower: beside
/// it the height leads there and back evenly, however the outline runs (it
/// was looked for along four lines only and came and went, 28 cm up and
/// down within a metre: Black Forest north, way 1058336117 at (2799,
/// -5416), 2026-12-26).
#[test]
fn nothing_jumps_beside_a_junctions_corner() {
    let (mut most, mut led) = (0.0f64, 0);
    for deg in [20.0f64, 35.0, 50.0, 65.0] {
        for k in 0..24 {
            let mut g = crate::junction::fixtures::crossing([0.0; 4]);
            let c = g.vertices[0];
            let y = g.edges[0].height_at(0.0).expect("a height");
            let (sin, cos) = deg.to_radians().sin_cos();
            let off = 0.5 * f64::from(k) - 6.0;
            let m = [c[0] - sin * off, c[1] + cos * off];
            let ends = [-25.0, 25.0].map(|t| [m[0] + cos * t, m[1] + sin * t]);
            let t = graph(
                &ends,
                vec![Road::straight(
                    &ends,
                    0,
                    1,
                    RoadClass::Path,
                    1.8,
                    move |_| y - 0.2,
                )],
            );
            let v = g.vertices.len() as u32;
            g.vertices.extend(ends);
            let mut e = t.edges[0].clone();
            e.id = crate::graph::EdgeId(77);
            e.osm_way = 77;
            (e.from, e.to) = (crate::graph::VertexId(v), crate::graph::VertexId(v + 1));
            g.edges.push(e);
            let n = RoadNetwork::new(g);
            let track = n.graph().edges.len() - 1;
            let at = |s: f64| {
                let q = [ends[0][0] + cos * s, ends[0][1] + sin * s];
                n.surface_height(track, s, q)
            };
            let mut last = at(1.0);
            for i in 21..980 {
                let h = at(0.05 * f64::from(i));
                most = most.max((h - last).abs());
                led += usize::from(h > y - 0.19);
                assert!((h - last).abs() < 0.04, "{deg} {off} {i}: {last} -> {h}");
                last = h;
            }
        }
    }
    assert!(led > 1000 && most > 0.002, "{led} {most}");
}

/// A road that ends on a track's ground, 20 cm above or under it: the ridden
/// height leads to its end from 3 m before it, straight on and beside it
/// (Black Forest north, way 956179504 at (-3866, 1613): 9.7 cm within 5 cm
/// of riding, 2026-12-27; twin tunnels at a gallery's end alike).
#[test]
fn nothing_jumps_at_a_roads_end() {
    for dh in [0.2, -0.2] {
        for (z, turn) in [(0.0, 0.0), (0.6, 0.0), (0.0, 0.08), (-0.8, -0.05)] {
            let v = [[0.0, 0.0], [60.0, 60.0 * turn], [-40.0, z], [40.0, z]];
            let n = RoadNetwork::new(graph(
                &v,
                vec![
                    Road::straight(&v, 0, 1, RoadClass::Residential, 6.0, move |_| 20.0 + dh),
                    Road::straight(&v, 2, 3, RoadClass::Track, 3.0, |_| 20.0),
                ],
            ));
            for side in [-1.2, 0.0, 1.2] {
                let at = |s: f64| n.surface_height(1, s, [-40.0 + s, z + side]);
                let mut last = at(20.0);
                assert!((last - 20.0).abs() < 1e-9);
                for k in 1..200 {
                    let h = at(20.0 + 0.05 * f64::from(k) * 2.0);
                    assert!((h - last).abs() < 0.03, "{dh} {z} {turn} {side} {k}");
                    last = h;
                }
                assert!((at(45.0) - 20.0 - dh).abs() < 1e-6, "on the road");
            }
        }
    }
}

/// A network grown by a block keeps the stretches found of a road round
/// which nothing changed (the first height on a road looks at every road
/// near it, too slow to do again in the tick after a block came), and looks
/// again where a road came or went.
#[test]
fn a_grown_network_keeps_its_stretches() {
    let empty =
        crate::passages::fixture::package("Fields", track_along_a_road(1.0, 0.12), &|_, _| 19.5);
    let made = |n: &RoadNetwork, e: usize| n.over[e].get().is_some();
    let old = RoadNetwork::new(track_along_a_road(1.0, 0.12));
    let found = old.over_stretches(1).to_vec();
    assert_eq!(found.len(), 1);
    let add = |z: f64| {
        let mut g = track_along_a_road(1.0, 0.12);
        let v = g.vertices.len() as u32;
        g.vertices.extend([[-90.0, z], [90.0, z]]);
        let mut e = g.edges[0].clone();
        e.id = crate::graph::EdgeId(99);
        (e.from, e.to) = (crate::graph::VertexId(v), crate::graph::VertexId(v + 1));
        e.points = vec![[-90.0, z], [90.0, z]];
        g.edges.push(e);
        g
    };
    // A road came 900 m away: kept, and the same as looked for anew.
    let far = old.regrown(add(900.0), &empty);
    assert!(made(&far, 1) && !made(&far, 2));
    let anew = RoadNetwork::new(add(900.0));
    let ranges = |n: &RoadNetwork| {
        let l = n.over_stretches(1);
        l.iter().map(Stretch::range).collect::<Vec<_>>()
    };
    assert_eq!(ranges(&far), ranges(&anew));
    // One came beside it: looked for again.
    let near = old.regrown(add(3.0), &empty);
    assert!(!made(&near, 1));
    assert_eq!(near.over_stretches(1).len(), 2);
}

/// The same whichever way the network was put together: the edge's place in
/// the list decides nothing.
#[test]
fn the_order_of_the_edges_does_not_matter() {
    let g = track_along_a_road(1.0, 0.12);
    let mut r = g.clone();
    r.edges.reverse();
    let (a, b) = (RoadNetwork::new(g), RoadNetwork::new(r));
    for s in [1.0, 30.0, 59.0] {
        let p = [-60.0 + s, 1.0];
        assert_eq!(a.surface_height(1, s, p), b.surface_height(1, s, p));
    }
}
