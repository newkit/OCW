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
