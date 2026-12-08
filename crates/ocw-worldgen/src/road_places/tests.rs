//! Places of carriageways (spec 4.8.10 W2c (2b-1)).

use super::*;
use ocw_world::graph::RoadClass;
use ocw_world::junction::JunctionSet;
use ocw_world::junction::fixtures::{Road, graph};
use ocw_world::junction::plan::SurfacePlan;

fn road(v: &[[f64; 2]], a: u32, b: u32, class: RoadClass, w: f64, h: f64) -> Road {
    Road::straight(v, a, b, class, w, move |_| h)
}

fn surfaces(g: &RoadGraph) -> Vec<PlannedSurface> {
    SurfacePlan::of(g, &JunctionSet::new(g)).surfaces
}

fn run(g: &RoadGraph) -> Places {
    group(g, &surfaces(g), |_| 0)
}

/// Two one-way carriageways side by side (their bands 1 m apart) are one
/// place, both edges inner (no strip of their own).
#[test]
fn two_carriageways_merge_into_one_place() {
    let v = [[0.0, 0.0], [100.0, 0.0], [0.0, 5.0], [100.0, 5.0]];
    let g = graph(
        &v,
        vec![
            road(&v, 0, 1, RoadClass::Primary, 4.0, 10.0),
            road(&v, 2, 3, RoadClass::Primary, 4.0, 10.0),
        ],
    );
    let p = run(&g);
    assert_eq!(p.places.len(), 1);
    let pl = &p.places[0];
    assert_eq!(pl.members.len(), 2);
    assert!(pl.members.iter().all(|m| m.inner), "{pl:?}");
    assert!(p.apart.is_empty());
}

/// Bands 3 m apart do not touch: no place.
#[test]
fn far_roads_are_no_place() {
    let v = [[0.0, 0.0], [100.0, 0.0], [0.0, 9.0], [100.0, 9.0]];
    let g = graph(
        &v,
        vec![
            road(&v, 0, 1, RoadClass::Primary, 4.0, 10.0),
            road(&v, 2, 3, RoadClass::Primary, 4.0, 10.0),
        ],
    );
    assert!(run(&g).places.is_empty());
}

/// A side road joining a through road: one place with the junction's
/// surface; the arms are not inner and the place has three arms.
#[test]
fn side_road_joins_with_its_surface() {
    let v = [[-100.0, 0.0], [0.0, 0.0], [100.0, 0.0], [0.0, 80.0]];
    let g = graph(
        &v,
        vec![
            road(&v, 0, 1, RoadClass::Secondary, 6.5, 10.0),
            road(&v, 1, 2, RoadClass::Secondary, 6.5, 10.0),
            road(&v, 1, 3, RoadClass::Residential, 5.0, 10.0),
        ],
    );
    let s = surfaces(&g);
    assert_eq!(s.len(), 1, "a patch at the T");
    let p = group(&g, &s, |_| 0);
    assert_eq!(p.places.len(), 1);
    let pl = &p.places[0];
    assert_eq!(pl.surfaces, vec![0]);
    assert_eq!(pl.members.len(), 3);
    assert!(pl.members.iter().all(|m| !m.inner));
    assert_eq!(pl.arms, 3);
    assert!(!pl.cut);
}

/// Two roads 5 m apart (bands touching) whose heights differ by 0.5 m are
/// kept apart for the height; at 0.2 m they join.
#[test]
fn height_keeps_touching_roads_apart() {
    let v = [[0.0, 0.0], [100.0, 0.0], [0.0, 5.0], [100.0, 5.0]];
    let mk = |h: f64| {
        graph(
            &v,
            vec![
                road(&v, 0, 1, RoadClass::Primary, 4.0, 10.0),
                road(&v, 2, 3, RoadClass::Primary, 4.0, 10.0 + h),
            ],
        )
    };
    let p = run(&mk(0.5));
    assert!(p.places.is_empty());
    assert_eq!(p.apart.len(), 1);
    assert_eq!(p.apart[0].why, Why::Height);
    assert!((p.apart[0].dh - 0.5).abs() < 1e-6);
    assert_eq!(run(&mk(0.2)).places.len(), 1);
}

/// A bridge crossing a road (no shared vertex) is kept apart; so is a
/// tunnel and a road of another layer.
#[test]
fn bridge_and_layer_join_only_at_their_vertices() {
    let v = [[-50.0, 0.0], [50.0, 0.0], [0.0, -50.0], [0.0, 50.0]];
    let mut g = graph(
        &v,
        vec![
            road(&v, 0, 1, RoadClass::Primary, 7.0, 10.0),
            road(&v, 2, 3, RoadClass::Residential, 5.0, 10.0),
        ],
    );
    // Crossing at the same height without tags: they would join …
    assert_eq!(run(&g).places.len(), 1);
    // … a bridge does not,
    g.edges[0].bridge = true;
    let p = run(&g);
    assert!(p.places.is_empty());
    assert_eq!(p.apart[0].why, Why::Bridge);
    g.edges[0].bridge = false;
    g.edges[1].tunnel = true;
    assert_eq!(run(&g).apart[0].why, Why::Tunnel);
    g.edges[1].tunnel = false;
    // … nor does another layer.
    let p = group(&g, &[], |e| if e == 1 { 1 } else { 0 });
    assert!(p.places.is_empty());
    assert_eq!(p.apart[0].why, Why::Layer);
}

/// A through road with sixteen junctions of two side roads each (32 arms)
/// is cut at through-road mouths; every part is within the limits
/// and flagged.
#[test]
fn a_large_cluster_is_cut_and_flagged() {
    let mut v = Vec::new();
    for i in 0..16 {
        v.push([i as f64 * 10.0, 0.0]);
    }
    for i in 0..16 {
        v.push([i as f64 * 10.0, 50.0]);
        v.push([i as f64 * 10.0, -50.0]);
    }
    let mut roads = Vec::new();
    for i in 0..15u32 {
        roads.push(road(&v, i, i + 1, RoadClass::Secondary, 6.0, 10.0));
    }
    for i in 0..16u32 {
        roads.push(road(&v, i, 16 + 2 * i, RoadClass::Residential, 4.0, 10.0));
        roads.push(road(&v, i, 17 + 2 * i, RoadClass::Residential, 4.0, 10.0));
    }
    let g = graph(&v, roads);
    let p = group(&g, &[], |_| 0);
    assert!(p.places.len() >= 2, "{} places", p.places.len());
    for pl in &p.places {
        assert!(pl.cut);
        assert!(!pl.oversize);
        assert!(pl.arms <= MAX_ARMS, "{} arms", pl.arms);
        assert!(pl.extent_m <= MAX_EXTENT_M);
    }
    let cuts: Vec<_> = p.apart.iter().filter(|a| a.why == Why::Limit).collect();
    assert!(!cuts.is_empty());
    assert!(
        cuts.iter().all(|a| a.a < 15 && a.b.is_none()),
        "cut at through-road edges"
    );
}

/// A star of 30 arms at one vertex cannot be cut: flagged oversize.
#[test]
fn a_star_that_cannot_be_cut_is_oversize() {
    let mut v = vec![[0.0, 0.0]];
    let mut roads = Vec::new();
    for k in 0..30u32 {
        let a = f64::from(k) * std::f64::consts::TAU / 30.0;
        v.push([60.0 * a.cos(), 60.0 * a.sin()]);
        roads.push(road(&v, 0, k + 1, RoadClass::Residential, 4.0, 10.0));
    }
    let g = graph(&v, roads);
    let p = group(&g, &[], |_| 0);
    assert_eq!(p.places.len(), 1);
    assert!(p.places[0].oversize);
    assert_eq!(p.places[0].arms, 30);
}

/// A Landstrasse-like split: a T junction with a one-way carriageway
/// running along the main road 5 m off: one place with the surface, the
/// parallel carriageway inner.
#[test]
fn a_junction_with_a_parallel_carriageway_is_one_place() {
    let v = [
        [-60.0, 0.0],
        [0.0, 0.0],
        [60.0, 0.0],
        [0.0, 70.0],
        [-60.0, -5.0],
        [60.0, -5.0],
    ];
    let g = graph(
        &v,
        vec![
            road(&v, 0, 1, RoadClass::Secondary, 4.0, 10.0),
            road(&v, 1, 2, RoadClass::Secondary, 4.0, 10.0),
            road(&v, 1, 3, RoadClass::Residential, 5.0, 10.0),
            road(&v, 4, 5, RoadClass::Secondary, 4.0, 10.0),
        ],
    );
    let s = surfaces(&g);
    let p = group(&g, &s, |_| 0);
    assert_eq!(p.places.len(), 1, "{:?}", p.places);
    let pl = &p.places[0];
    assert_eq!(pl.surfaces.len(), 1);
    assert_eq!(pl.members.len(), 4);
    let par = pl.members.iter().find(|m| m.edge == 3).unwrap();
    assert!(par.inner);
}
