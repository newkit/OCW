//! Places of carriageways (spec 4.8.10 W2c (2b-1)).

use super::*;
use std::collections::HashSet;

use ocw_world::graph::RoadClass;
use ocw_world::junction::JunctionSet;
use ocw_world::junction::fixtures::{Road, graph};
use ocw_world::junction::place::{PlaceSurface, StoredPlace};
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

fn run_portal(g: &RoadGraph) -> Places {
    use crate::junction_heights::{Walls, pairs};
    let ps = pairs(g, |_| 0, &Walls::default());
    group_with_portals(g, &surfaces(g), |_| 0, &SharedPortals::from_pairs(g, &ps))
}

fn split_portal() -> RoadGraph {
    use ocw_world::graph::Oneway;
    let v = [
        [-60.0, 0.0],
        [0.0, 0.0],
        [100.0, 0.0],
        [-60.0, 5.0],
        [0.0, 5.0],
        [100.0, 5.0],
    ];
    let mut g = graph(
        &v,
        vec![
            road(&v, 0, 1, RoadClass::Trunk, 7.5, 10.0),
            Road::straight(&v, 4, 3, RoadClass::Trunk, 7.5, |s| 10.03 + 0.04 * s),
            road(&v, 1, 2, RoadClass::Trunk, 7.5, 10.0),
            road(&v, 5, 4, RoadClass::Trunk, 7.5, 10.03),
        ],
    );
    for (i, e) in g.edges.iter_mut().enumerate() {
        e.oneway = Oneway::Forward;
        if i >= 2 {
            e.tunnel = true;
            e.name = Some("Test tunnel".into());
        }
    }
    g
}

#[test]
fn short_parallel_departure_from_a_common_portal_keeps_its_ledge() {
    let mut g = split_portal();
    for _ in 0..2 {
        let p = run_portal(&g);
        assert!(p.places.is_empty(), "{:?}", p.places);
        assert!(
            p.apart
                .iter()
                .any(|a| a.why == Why::Height && a.a == 0 && a.b == Some(1))
        );
        g.edges.swap(0, 1);
        g.edges.swap(2, 3);
    }
}

#[test]
fn a_portal_does_not_remove_other_meetings() {
    use ocw_world::graph::Oneway;
    let present = |g: &RoadGraph| {
        assert!(run_portal(g).places.iter().any(|p| {
            [0, 1]
                .iter()
                .all(|e| p.members.iter().any(|m| m.edge == *e))
        }));
    };
    let mut g = split_portal();
    g.edges[3].name = Some("Another tunnel".into());
    present(&g);
    let mut g = split_portal();
    g.edges[3].tunnel = false;
    present(&g);
    let mut g = split_portal();
    g.edges[1].oneway = Oneway::No;
    present(&g);
    let mut g = split_portal();
    g.edges[1].oneway = Oneway::Backward;
    g.edges[3].oneway = Oneway::Backward;
    present(&g);
    let mut g = split_portal();
    g.edges[1].profile.fill(10.03);
    present(&g);
    let mut g = split_portal();
    g.edges[3].profile.fill(11.0);
    present(&g);
    let mut g = split_portal();
    g.edges[1].points.insert(1, [-4.0, -1.0]);
    present(&g);
    let mut g = split_portal();
    let mut third = g.edges[0].clone();
    third.id = ocw_world::graph::EdgeId(90);
    third.points[0] = [-60.0, -32.0];
    third.from = g.edges[1].to;
    g.edges.push(third);
    present(&g);
}

#[test]
fn separate_tunnels_cannot_cancel_an_approach_place() {
    let mut g = split_portal();
    g.vertices[5] = [100.0, 55.0];
    g.edges[3].points[0] = g.vertices[5];
    assert_eq!(run_portal(&g).places.len(), 1);
}

#[test]
fn oblique_close_approach_is_independent_of_edge_order() {
    let mut g = split_portal();
    g.vertices[3..6].copy_from_slice(&[[-60.6, 13.05], [-0.6, 1.05], [100.0, 1.05]]);
    for e in &mut g.edges {
        e.points = vec![g.vertices[e.from.0 as usize], g.vertices[e.to.0 as usize]];
    }
    let count = run_portal(&g).places.len();
    g.edges.swap(0, 1);
    assert_eq!(run_portal(&g).places.len(), count);
    assert_eq!(count, 1);
}

#[test]
fn a_mapped_wall_between_tunnels_preserves_the_place() {
    use crate::junction_heights::{WallKind, Walls, pairs};
    let g = split_portal();
    let walls = Walls::new([(WallKind::Wall, vec![[40.0, 2.0], [60.0, 2.0]])]);
    let ps = pairs(&g, |_| 0, &walls);
    let p = group_with_portals(
        &g,
        &surfaces(&g),
        |_| 0,
        &SharedPortals::from_pairs(&g, &ps),
    );
    assert_eq!(p.places.len(), 1);
    // Without a height plan, fall back to ordinary grouping.
    assert_eq!(run(&g).places.len(), 1);
}

#[test]
fn shared_portals_follow_their_vertices_through_block_cuts() {
    use crate::junction_heights::{Walls, pairs};
    use crate::road_blocks::{Lines, cut_at_lines};

    for line in [50.0, -25.0, -4.0] {
        let mut g = split_portal();
        let ps = pairs(&g, |_| 0, &Walls::default());
        let portals = SharedPortals::from_pairs(&g, &ps);
        assert!(!portals.is_empty());
        cut_at_lines(
            &mut g,
            &Lines {
                zone: None,
                e0: -line,
                n0: 4000.0,
                block_m: 8000.0,
            },
        );
        assert_eq!(g.edges.len(), 6);
        let plain = run(&g);
        assert!(!plain.places.is_empty(), "{line}");
        let measured = group_with_portals(&g, &surfaces(&g), |_| 0, &portals);
        if line == -4.0 {
            // A boundary inside the contact creates more than two arms.
            // That is not a single pair of independent strips.
            assert_eq!(measured.places, plain.places);
        } else {
            assert!(
                measured.places.is_empty(),
                "cut at {line} m left {:?}",
                measured.places
            );
        }
    }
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

// --- W2c (2b-2): the grouping rules after the Tenerife knot, Q10, outlines --

fn no_dress(_: usize) -> SideDress {
    SideDress::default()
}

fn member(edge: u32, s0: f64, s1: f64, open: [bool; 2]) -> Member {
    Member {
        edge,
        s0,
        s1,
        inner: false,
        open,
    }
}

fn place_of(members: Vec<Member>) -> Place {
    Place {
        members,
        surfaces: Vec::new(),
        arms: 0,
        extent_m: 0.0,
        centre: [0.0; 2],
        cut: false,
        oversize: false,
        stretch_cut: false,
        long_mouths: 0,
    }
}

fn dot2(a: P2, b: P2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

/// R-b: a road that leaves the place and comes back within 25 m is one
/// stretch (one member, the strip between in the place); one coming back
/// after more stays two runs.
#[test]
fn a_road_coming_back_within_25_m_is_one_stretch() {
    let mk = |bump: &[[f64; 2]]| {
        let mut pts = vec![[-60.0, 4.8], [-25.0, 4.8]];
        pts.extend_from_slice(bump);
        pts.extend([[25.0, 4.8], [60.0, 4.8]]);
        let v = [[-60.0, 0.0], [60.0, 0.0], [-60.0, 4.8], [60.0, 4.8]];
        let mut b = road(&v, 2, 3, RoadClass::Residential, 4.0, 10.0);
        b.points = pts;
        graph(&v, vec![road(&v, 0, 1, RoadClass::Primary, 4.0, 10.0), b])
    };
    // Away for about 16 m.
    let near = mk(&[[-8.0, 4.8], [-4.0, 12.0], [4.0, 12.0], [8.0, 4.8]]);
    let p = group(&near, &[], |_| 0);
    assert_eq!(p.places.len(), 1, "{:?}", p.places);
    let runs: Vec<_> = p.places[0].members.iter().filter(|m| m.edge == 1).collect();
    assert_eq!(runs.len(), 1, "one stretch: {runs:?}");
    // Away for about 46 m: two runs.
    let far = mk(&[[-23.0, 4.8], [-19.0, 12.0], [19.0, 12.0], [23.0, 4.8]]);
    let p = group(&far, &[], |_| 0);
    let runs: usize = p
        .places
        .iter()
        .map(|pl| pl.members.iter().filter(|m| m.edge == 1).count())
        .sum();
    assert_eq!(runs, 2, "{:?}", p.places);
}

/// Q10 (a): two carriageways side by side for 600 m (no junction to cut at)
/// are cut into three places within the limit, at full-width rows square
/// to the roads, away from the side road's junction at 300 m.
#[test]
fn a_long_side_by_side_stretch_is_cut_every_250_m() {
    let v = [
        [0.0, 0.0],
        [300.0, 0.0],
        [600.0, 0.0],
        [0.0, 4.8],
        [600.0, 4.8],
        [300.0, -60.0],
    ];
    let g = graph(
        &v,
        vec![
            road(&v, 0, 1, RoadClass::Primary, 4.0, 10.0),
            road(&v, 1, 2, RoadClass::Primary, 4.0, 10.0),
            road(&v, 3, 4, RoadClass::Primary, 4.0, 10.0),
            road(&v, 1, 5, RoadClass::Residential, 4.0, 10.0),
        ],
    );
    let p = group(&g, &[], |_| 0);
    let long: Vec<_> = p.places.iter().filter(|x| x.stretch_cut).collect();
    assert_eq!(long.len(), 3, "{:?}", p.places);
    assert_eq!(p.stretch_cuts, 3);
    for pl in &long {
        assert!(!pl.oversize, "{pl:?}");
        assert!(pl.extent_m <= MAX_EXTENT_M, "{}", pl.extent_m);
    }
    let cuts: Vec<_> = p.apart.iter().filter(|a| a.why == Why::Limit).collect();
    assert_eq!(cuts.len(), 2);
    for c in &cuts {
        assert!(
            (c.at[0] - 300.0).abs() > 80.0,
            "cut near the junction: {:?}",
            c.at
        );
    }
    // The middle place: both carriageways enter and leave it (4 arms) and
    // the side road's mouth; its outline has square rows at the cuts.
    let mid = long
        .iter()
        .find(|x| x.members.iter().any(|m| m.edge == 3))
        .unwrap();
    assert_eq!(mid.arms, 5, "{mid:?}");
    let o = outline(&g, &[], mid, &no_dress);
    assert_eq!(o.outer.len(), 1);
    assert!(o.holes.is_empty());
    assert_eq!(o.checks.lost_mouths, 0, "{:?}", o.checks);
    // The two carriageways leave each cut side by side, 0.8 m apart: one
    // row across both.
    assert_eq!(o.mouths.len(), 3, "{:?}", o.mouths);
    assert_eq!(o.checks.joined_mouths, 2);
    for m in o.mouths.iter().filter(|m| m.edges.len() == 2) {
        let row = sub(m.row[1], m.row[0]);
        assert!(dot2(row, m.out).abs() < 0.05, "square: {m:?}");
        assert!((norm(row) - 8.8).abs() < 0.1, "full width: {m:?}");
    }
}

/// Two carriageways 0.8 m apart: one outline with the gap closed (R11),
/// no hole, no mouth (dead ends), no sharp corner.
#[test]
fn carriageways_close_to_each_other_get_one_outline() {
    let v = [[0.0, 0.0], [100.0, 0.0], [0.0, 4.8], [100.0, 4.8]];
    let g = graph(
        &v,
        vec![
            road(&v, 0, 1, RoadClass::Primary, 4.0, 10.0),
            road(&v, 2, 3, RoadClass::Primary, 4.0, 10.0),
        ],
    );
    let p = group(&g, &[], |_| 0);
    assert_eq!(p.places.len(), 1);
    let o = outline(&g, &[], &p.places[0], &no_dress);
    assert_eq!(o.outer.len(), 1);
    assert!(o.holes.is_empty() && o.painted.is_empty());
    assert!((o.area_m2 - 880.0).abs() < 5.0, "{} m²", o.area_m2);
    assert!(o.mouths.is_empty());
    assert_eq!(o.checks.sharp, 0, "{:?}", o.checks);
    let sides: HashSet<u32> = o.outer[0]
        .tags
        .iter()
        .filter_map(|t| match t {
            Tag::Side { edge, .. } => Some(*edge),
            _ => None,
        })
        .collect();
    assert_eq!(sides, HashSet::from([0, 1]));
}

/// The gap between two carriageways that part for 30 m and meet again
/// is a kerbed island (a hole); one under 1 m wide is paved and painted.
#[test]
fn islands_between_carriageways() {
    let lens = |dz: f64, base: f64| {
        let v = [[0.0, 0.0], [100.0, 0.0], [0.0, base], [100.0, base]];
        let mut b = road(&v, 2, 3, RoadClass::Primary, 4.0, 10.0);
        b.points = vec![
            [0.0, base],
            [30.0, base],
            [35.0, base + dz],
            [55.0, base + dz],
            [60.0, base],
            [100.0, base],
        ];
        let g = graph(&v, vec![road(&v, 0, 1, RoadClass::Primary, 4.0, 10.0), b]);
        let pl = place_of(vec![
            member(0, 0.0, 100.0, [false; 2]),
            member(1, 0.0, g.edges[1].length_m(), [false; 2]),
        ]);
        outline(&g, &[], &pl, &no_dress)
    };
    let o = lens(4.2, 4.8);
    assert_eq!(o.outer.len(), 1);
    assert_eq!(o.holes.len(), 1, "{:?}", o.checks);
    assert!(o.holes[0].area() > 80.0, "{}", o.holes[0].area());
    assert!(o.holes[0].tags.iter().all(|t| *t == Tag::Island));
    assert!(o.painted.is_empty());
    // Overlapping bands with a 0.6 m slit between them for 25 m.
    let o = lens(0.8, 3.8);
    assert!(o.holes.is_empty(), "{:?}", o.holes.len());
    assert_eq!(o.painted.len(), 1);
    assert!(o.painted[0].area() > 4.0);
}

/// A T junction without a surface (a hub): one outline, the two inside
/// corners filleted with the side road's corner radius, three square
/// mouth rows past the fillets, no sharp corner and no kink.
#[test]
fn a_hub_gets_fillets_and_square_mouths() {
    let v = [[-60.0, 0.0], [0.0, 0.0], [60.0, 0.0], [0.0, 60.0]];
    let g = graph(
        &v,
        vec![
            road(&v, 0, 1, RoadClass::Secondary, 6.5, 10.0),
            road(&v, 1, 2, RoadClass::Secondary, 6.5, 10.0),
            road(&v, 1, 3, RoadClass::Residential, 5.0, 10.0),
        ],
    );
    let p = group(&g, &[], |_| 0);
    assert_eq!(p.places.len(), 1);
    let pl = &p.places[0];
    assert_eq!(pl.arms, 3);
    let o = outline(&g, &[], pl, &|_| SideDress {
        sidewalk_m: [2.0, 0.0],
        kerb_m: 0.12,
    });
    assert_eq!(o.outer.len(), 1);
    assert!(o.holes.is_empty());
    assert_eq!(o.checks.fillets, 2);
    assert_eq!(o.mouths.len(), 3, "{:?}", o.mouths);
    assert_eq!(o.checks.lost_mouths, 0);
    assert_eq!(o.checks.sharp, 0, "{:?}", o.checks);
    assert_eq!(o.checks.kinks, 0, "{:?}", o.checks);
    // The side road's run reaches past the fillets (radius 6 m): its mouth
    // lies beyond 3.25 + 6 m.
    let side = pl.members.iter().position(|m| m.edge == 2).unwrap();
    assert!(o.spans[side][1] > 9.25, "{:?}", o.spans[side]);
    for m in &o.mouths {
        let row = sub(m.row[1], m.row[0]);
        assert!(dot2(row, m.out).abs() < 0.02, "square: {m:?}");
        let w = g.edges[m.edges[0] as usize].width_m;
        assert!((norm(row) - w).abs() < 0.05, "full width: {m:?}");
    }
    let tags = &o.outer[0].tags;
    assert!(tags.contains(&Tag::Fillet));
    // The side road's two sides, each with its own sidewalk.
    let sides: Vec<_> = tags
        .iter()
        .filter_map(|t| match t {
            Tag::Side {
                edge: 2,
                left,
                sidewalk_m,
                kerb_m,
            } => Some((*left, *sidewalk_m, *kerb_m)),
            _ => None,
        })
        .collect();
    assert!(
        sides.contains(&(true, 2.0, 0.12)) && sides.contains(&(false, 0.0, 0.12)),
        "{sides:?}"
    );
    // Left seen along the side road (+z, x east, z south) is east, x > 0
    // (W2c (3): the sides were mirrored, a one-sided sidewalk drawn on the
    // place's other side).
    let r = &o.outer[0];
    let n = r.pts.len();
    for k in 0..n {
        if let Tag::Side { edge: 2, left, .. } = r.tags[k] {
            let mid = (r.pts[k][0] + r.pts[(k + 1) % n][0]) / 2.0;
            assert_eq!(left, mid > 0.0, "piece {k} at x {mid}");
        }
    }
}

/// R8 before meshing (W2c (3)): a ring with square corners, a needle and
/// a mouth row – the needle is cut off, the corners rounded (no point off
/// the mouth turning more than one arc step, the arcs within their
/// pieces), the mouth row's corners kept where they were.
#[test]
fn clean_ring_rounds_corners_and_cuts_spikes() {
    let side = Tag::Side {
        edge: 0,
        left: true,
        sidewalk_m: 2.0,
        kerb_m: 0.12,
    };
    let pts: Vec<P2> = vec![
        [0.0, 0.0],
        [5.0, 0.0],
        [15.0, 0.0],
        [20.0, 0.0],
        [20.0, 10.0],
        [10.05, 10.0],
        [10.0, 13.0],
        [9.95, 10.0],
        [0.0, 10.0],
    ];
    let mut tags = vec![side; pts.len()];
    tags[1] = Tag::Mouth(0);
    let mut r = Ring { pts, tags };
    let (cut, rounded) = outline::clean_ring(&mut r, 6.0);
    assert_eq!((cut, rounded), (1, 4), "{r:?}");
    let n = r.pts.len();
    assert_eq!(r.tags.len(), n);
    let m = r
        .tags
        .iter()
        .position(|t| *t == Tag::Mouth(0))
        .expect("mouth");
    assert_eq!(r.pts[m], [5.0, 0.0]);
    assert_eq!(r.pts[(m + 1) % n], [15.0, 0.0]);
    for k in 0..n {
        let (a, b, c) = (r.pts[(k + n - 1) % n], r.pts[k], r.pts[(k + 1) % n]);
        let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
        let turn = (u[0] * v[1] - u[1] * v[0])
            .atan2(u[0] * v[0] + u[1] * v[1])
            .to_degrees();
        assert!(turn.abs() <= 15.5, "point {k} {b:?} turns {turn:.1}°");
        assert!(b[1] < 10.0 + 1e-9, "the needle is gone: {b:?}");
    }
    assert!(r.area() > 185.0 && r.area() < 200.0, "{}", r.area());
}

/// A hairpin corner (turning about 170°, too big to cut as a spike) is
/// rounded the way it turns: no needle doubling back (the arc's sweep
/// once took the other way round, Liechtenstein at (-2376.8, 2909.6)).
#[test]
fn clean_ring_rounds_a_hairpin_without_a_needle() {
    let side = Tag::Side {
        edge: 0,
        left: true,
        sidewalk_m: 0.0,
        kerb_m: 0.12,
    };
    let pts: Vec<P2> = vec![[0.0, 0.0], [30.0, 0.0], [0.0, 2.0], [-5.0, 1.0]];
    let mut r = Ring {
        tags: vec![side; pts.len()],
        pts,
    };
    let before = r.area().abs();
    outline::clean_ring(&mut r, 6.0);
    let n = r.pts.len();
    for k in 0..n {
        let (a, b, c) = (r.pts[(k + n - 1) % n], r.pts[k], r.pts[(k + 1) % n]);
        let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
        let turn = (u[0] * v[1] - u[1] * v[0])
            .atan2(u[0] * v[0] + u[1] * v[1])
            .to_degrees();
        assert!(
            turn.abs() <= 120.0,
            "point {k} {b:?} turns {turn:.1}° in {r:?}"
        );
        assert!(b[0] <= 30.0 + 1e-9, "the hairpin stays inside: {b:?}");
    }
    // The arc cuts the thin tip (its tangents reach 45 % along the pieces).
    let after = r.area().abs();
    assert!(
        after < before && after > 0.7 * before,
        "{after} vs {before}"
    );
}

/// A split of a two-way road into two one-ways (as at Tenerife vertex
/// 14490): one place, its gore kept open (no fillet in a narrow corner),
/// three square mouths, no kink.
#[test]
fn a_split_keeps_its_gore() {
    let v = [[-60.0, 0.0], [0.0, 0.0], [60.0, 14.0], [60.0, -14.0]];
    let g = graph(
        &v,
        vec![
            road(&v, 0, 1, RoadClass::Secondary, 7.0, 10.0),
            road(&v, 1, 2, RoadClass::Secondary, 3.5, 10.0),
            road(&v, 1, 3, RoadClass::Secondary, 3.5, 10.0),
        ],
    );
    let p = group(&g, &[], |_| 0);
    assert_eq!(p.places.len(), 1, "{:?}", p.places);
    let o = outline(&g, &[], &p.places[0], &no_dress);
    assert_eq!(o.outer.len(), 1);
    assert_eq!(o.checks.fillets, 0, "{:?}", o.checks);
    assert_eq!(o.mouths.len(), 3, "{:?}", o.mouths);
    assert_eq!(o.checks.lost_mouths, 0);
    assert_eq!(o.checks.kinks, 0, "{:?}", o.checks);
}

/// The golden places on the published Tenerife package (run on a build
/// machine with `OCW_GOLDEN_TENERIFE=path/to/tenerife.ocwpkg cargo test
/// -p ocw-worldgen --release golden_tenerife -- --ignored`): the knot 2359
/// is one place with 8 arms and two kerbed holes (the island and the gore),
/// the split at vertex 14490 one place of three arms; both stored (JNCT
/// layout 6) and solved as one field (W2c (2b-3)), ridden as drawn.
#[test]
#[ignore = "needs the Tenerife package"]
fn golden_tenerife_knot_and_split() {
    let Ok(path) = std::env::var("OCW_GOLDEN_TENERIFE") else {
        return;
    };
    let pkg = ocw_world::WorldPackage::from_bytes(&std::fs::read(path).unwrap()).unwrap();
    let g = pkg.graph.clone().unwrap();
    let js = match pkg.junctions.as_ref() {
        Some(j) => JunctionSet::with_index(&g, j.index_for(&g)),
        None => JunctionSet::new(&g),
    };
    let plan = SurfacePlan::of(&g, &js);
    let p = group(&g, &plan.surfaces, |_| 0);
    let has = |pl: &Place, e: u32| pl.members.iter().any(|m| m.edge == e);
    let knot = p
        .places
        .iter()
        .find(|pl| has(pl, 10517) && has(pl, 44662))
        .expect("the knot");
    let o = outline(&g, &plan.surfaces, knot, &no_dress);
    eprintln!(
        "knot: {} arms, {:.0} m, {} surfaces, outline {} piece(s) {:.0} m², holes {:?}, painted {}, mouths {}, {:?}",
        knot.arms,
        knot.extent_m,
        knot.surfaces.len(),
        o.outer.len(),
        o.area_m2,
        o.holes.iter().map(Ring::area).collect::<Vec<_>>(),
        o.painted.len(),
        o.mouths.len(),
        o.checks
    );
    assert_eq!(knot.arms, 8);
    assert!(!knot.oversize);
    assert_eq!(o.outer.len(), 1);
    assert_eq!(o.holes.len(), 2, "the island and the gore");
    let split = p
        .places
        .iter()
        .find(|pl| has(pl, 12657) && has(pl, 32818) && has(pl, 32819) && !has(pl, 10517))
        .expect("the split");
    let o = outline(&g, &plan.surfaces, split, &no_dress);
    eprintln!(
        "split 14490: {} arms, {:.0} m, outline {} piece(s), mouths {}, {:?}",
        split.arms,
        split.extent_m,
        o.outer.len(),
        o.mouths.len(),
        o.checks
    );
    assert_eq!(split.arms, 3);
    assert_eq!(o.outer.len(), 1);
    let split_o = o;
    // W2c (2b-3): both stored and solved as one field each.
    let knot_o = outline(&g, &plan.surfaces, knot, &no_dress);
    let mut recs = Vec::new();
    for (name, pl, o) in [("knot", knot, &knot_o), ("split", split, &split_o)] {
        let (rec, st) = solve(&g, &js, &plan.surfaces, pl, o);
        let mut d = st.to_today.clone();
        d.sort_by(f32::total_cmp);
        eprintln!(
            "{name} solved: {:?}, {} points ({} hard, {} data, {} free), {} triangles, {} steps, hard off {:.5} m, grade off {:.4}, against today median {:.3} max {:.3} m",
            st.failed,
            st.points,
            st.hard,
            st.data,
            st.free,
            st.triangles,
            st.iterations,
            st.hard_dev_m,
            st.slope_dev,
            d.get(d.len() / 2).copied().unwrap_or(0.0),
            d.last().copied().unwrap_or(0.0),
        );
        assert_eq!(st.failed, None, "{name}");
        assert!(rec.solved());
        assert!(st.hard_dev_m < 1e-3, "{name}: {st:?}");
        assert!(st.slope_dev < 0.05, "{name}: grade off by {}", st.slope_dev);
        assert_eq!(rec.mouths.len(), o.mouths.len());
        assert_eq!(rec.holes.len(), o.holes.len());
        recs.push(rec);
    }
    assert_eq!(recs[0].arms, 8);
    assert_eq!(recs[0].holes.len(), 2);
    assert_eq!(recs[1].arms, 3);
    // Stored: the record round-trips and is ridden as drawn.
    let mut index = match pkg.junctions.as_ref().and_then(|j| j.index_for(&g)) {
        Some(i) => (*i).clone(),
        None => ocw_world::junction::section::JunctionIndex::of_set(&g, &js, 0),
    };
    index.places = recs.clone().into();
    let mut b = Vec::new();
    ocw_world::junction::section::write_junctions(&index, &mut b);
    let back = ocw_world::junction::section::read_junctions(&b).unwrap();
    assert_eq!(back.places, recs.clone().into());
    let stored = JunctionSet::with_index(&g, Some(std::sync::Arc::new(back)));
    for (pi, rec) in recs.iter().enumerate() {
        let surf = PlaceSurface::of(rec).unwrap();
        let mesh = stored.place_surface(&g, pi).expect("drawn");
        for (i, m) in rec.members.iter().enumerate() {
            let e = m.edge as usize;
            let ed = &g.edges[e];
            let cum = {
                let mut c = vec![0.0];
                for w in ed.points.windows(2) {
                    c.push(c.last().unwrap() + norm(sub(w[1], w[0])));
                }
                c
            };
            let mut s = f64::from(m.s0);
            while s <= f64::from(m.s1) {
                let q = ocw_world::junction::frame_at(&ed.points, &cum, s).0;
                if let Some(drawn) =
                    surf.height_on(rec, i, s, q, || stored.strip_height(&g, e, s, q))
                {
                    // Ridden as drawn (W2c (2b-4)): the drawn mesh's
                    // triangles; the hand-over's smoothstep within 1 cm (pieces of 0.5 m:
                    // about a twelfth of the step over it).
                    let ridden = stored.place_height(&g, e, s, q).expect("ridden");
                    if place_on_is(&stored, &g, e, s, q, pi) {
                        assert_eq!(Some(ridden), mesh.height_at(q), "edge {e} at {s}");
                    }
                    assert!((ridden - drawn).abs() < 1e-2, "edge {e} at {s}");
                }
                s += 0.5;
            }
        }
    }
}

// --- W2c (2b-3): the record and the one-field solve ---------------------------

/// A T junction without a surface whose roads climb: the through road 4 %
/// (12.4 m at the junction), the side road 8 % up from it.
fn sloped_t() -> RoadGraph {
    let v = [[-60.0, 0.0], [0.0, 0.0], [60.0, 0.0], [0.0, 60.0]];
    graph(
        &v,
        vec![
            Road::straight(&v, 0, 1, RoadClass::Secondary, 6.5, |d| 10.0 + 0.04 * d),
            Road::straight(&v, 1, 2, RoadClass::Secondary, 6.5, |d| 12.4 + 0.04 * d),
            Road::straight(&v, 1, 3, RoadClass::Residential, 5.0, |d| 12.4 + 0.08 * d),
        ],
    )
}

type Solved = (RoadGraph, JunctionSet, Place, StoredPlace, SolveStats);

fn solved_t() -> Solved {
    let g = sloped_t();
    let js = JunctionSet::new(&g);
    let p = group(&g, &[], |_| 0);
    assert_eq!(p.places.len(), 1);
    let pl = p.places[0].clone();
    let o = outline(&g, &[], &pl, &no_dress);
    let (rec, st) = solve(&g, &js, &[], &pl, &o);
    (g, js, pl, rec, st)
}

/// The point `s` metres along a straight edge.
fn along(g: &RoadGraph, e: usize, s: f64) -> P2 {
    let ed = &g.edges[e];
    let t = s / ed.length_m();
    [
        ed.points[0][0] + (ed.points[1][0] - ed.points[0][0]) * t,
        ed.points[0][1] + (ed.points[1][1] - ed.points[0][1]) * t,
    ]
}

/// The mouth rows are hard: every point of a row has its strip's height,
/// the surface holds it; the solve succeeds and stores every point.
#[test]
fn the_solve_holds_the_mouth_rows() {
    let (g, js, _, rec, st) = solved_t();
    assert_eq!(st.failed, None, "{st:?}");
    assert!(rec.solved());
    assert_eq!(rec.heights.len(), rec.point_count());
    assert_eq!(rec.mouths.len(), 3);
    assert!(st.hard >= 3 * 3, "every row cut every 3 m: {st:?}");
    assert!(st.hard_dev_m < 1e-3, "to the millimetre: {st:?}");
    let surf = PlaceSurface::of(&rec).unwrap();
    // The middle of each row, 1 cm inside: the strip's height there.
    for m in &rec.mouths {
        let (a, b) = (rec.at(m.row[0]), rec.at(m.row[1]));
        let out = [f64::from(m.out[0]), f64::from(m.out[1])];
        let q = [
            (a[0] + b[0]) / 2.0 - 0.01 * out[0],
            (a[1] + b[1]) / 2.0 - 0.01 * out[1],
        ];
        let e = m.edges[0] as usize;
        let ed = &g.edges[e];
        let s = dot2(sub(q, ed.points[0]), sub(ed.points[1], ed.points[0])) / ed.length_m();
        let want = js.strip_height(&g, e, s, q);
        let got = surf.height_at(q).expect("on the surface");
        assert!((got - want).abs() < 2e-3, "row of {e}: {got} vs {want}");
    }
}

/// The arms run on in their own slope over the hand-over, and the field
/// follows its roads: the through road's centre line keeps its profile,
/// the side road its own off the through road's carriageway and the
/// through road's height on it (R1).
#[test]
fn the_arms_match_in_slope_and_the_field_follows_its_roads() {
    let (g, _, pl, rec, st) = solved_t();
    assert!(st.slope_dev < 0.005, "{st:?}");
    let surf = PlaceSurface::of(&rec).unwrap();
    for (i, m) in pl.members.iter().enumerate() {
        let e = m.edge as usize;
        let ed = &g.edges[e];
        let (s0, s1) = (f64::from(rec.members[i].s0), f64::from(rec.members[i].s1));
        let mut s = s0 + 0.05;
        while s < s1 - 0.05 {
            let h = surf.height_at(along(&g, e, s)).expect("on the surface");
            let profile = ed.height_at(s).unwrap();
            if ed.class == RoadClass::Secondary {
                let q = along(&g, e, s);
                let tri: Vec<[[f64; 3]; 3]> = surf
                    .triangles
                    .iter()
                    .map(|t| t.map(|i| surf.vertices[i as usize]))
                    .filter(|t| {
                        let c = |a: [f64; 3], b: [f64; 3]| {
                            (b[0] - a[0]) * (q[1] - a[2]) - (b[2] - a[2]) * (q[0] - a[0])
                        };
                        let (x, y, z) = (c(t[0], t[1]), c(t[1], t[2]), c(t[2], t[0]));
                        (x >= 0.0 && y >= 0.0 && z >= 0.0) || (x <= 0.0 && y <= 0.0 && z <= 0.0)
                    })
                    .collect();
                assert!(
                    (h - profile).abs() < 0.01,
                    "edge {e} at {s}: {h} vs {profile}; triangles {tri:?}"
                );
            } else if s > 6.0 {
                assert!(
                    (h - profile).abs() < 0.02,
                    "edge {e} at {s}: {h} vs {profile}"
                );
            }
            s += 0.5;
        }
    }
    // 2 m up the side road, on the through road's carriageway: the
    // through road's height (12.4 m), not the side road's 12.56 m.
    let h = surf.height_at([0.0, 2.0]).unwrap();
    assert!((h - 12.4).abs() < 0.01, "{h}");
}

/// The hand-over is continuous: at its mouth row a strip and the place
/// have one height, and over the hand-over the ridden height has no step.
#[test]
fn the_hand_over_is_continuous() {
    let (g, js, _, rec, _) = solved_t();
    let surf = PlaceSurface::of(&rec).unwrap();
    for (i, m) in rec.members.iter().enumerate() {
        let e = m.edge as usize;
        for (open, s_end, dir) in [
            (m.open[0], f64::from(m.s0), 1.0),
            (m.open[1], f64::from(m.s1), -1.0),
        ] {
            if !open {
                continue;
            }
            let ride = |s: f64| {
                let q = along(&g, e, s);
                surf.height_on(&rec, i, s, q, || js.strip_height(&g, e, s, q))
                    .unwrap()
            };
            let strip = js.strip_height(&g, e, s_end, along(&g, e, s_end));
            assert!((ride(s_end) - strip).abs() < 1e-6, "edge {e} at its row");
            let mut last = ride(s_end);
            for k in 1..=300 {
                let s = s_end + dir * 0.01 * k as f64;
                let h = ride(s);
                assert!(
                    (h - last).abs() < 0.08 * 0.01 + 1e-3,
                    "edge {e} at {s}: {last} -> {h}"
                );
                last = h;
            }
        }
    }
}

/// The record as the package stores it: it round-trips, and the ridden
/// height of the stored place (the junction set's lookup) is the drawn one.
#[test]
fn the_stored_place_is_ridden_as_drawn() {
    use ocw_world::junction::section::{JunctionIndex, read_junctions, write_junctions};
    let (g, js, _, rec, _) = solved_t();
    let mut index = JunctionIndex::of_set(&g, &js, 0);
    index.places = vec![rec.clone()].into();
    let mut b = Vec::new();
    write_junctions(&index, &mut b);
    let back = read_junctions(&b).unwrap();
    assert_eq!(back, index);
    let stored = JunctionSet::with_index(&g, Some(std::sync::Arc::new(back)));
    let surf = PlaceSurface::of(&rec).unwrap();
    let mut n = 0;
    for (i, m) in rec.members.iter().enumerate() {
        let e = m.edge as usize;
        let mut s = f64::from(m.s0);
        while s <= f64::from(m.s1) {
            let c = along(&g, e, s);
            let q = [c[0] + 0.3, c[1] - 0.2];
            // The design at q's own station (the 0.3 m off the line moves
            // it along the road).
            let ed = &g.edges[e];
            let (sq, _) = ocw_world::junction::placed::station(
                ed,
                &ocw_world::junction::cumulative_lengths(&ed.points),
                q,
            );
            if let Some(drawn) =
                surf.height_on(&rec, i, sq, q, || stored.strip_height(&g, e, sq, q))
            {
                // Ridden as drawn (W2c (2b-4)): the drawn mesh's
                // triangles; the hand-over's smoothstep within 1 cm (pieces of 0.5 m:
                // about a twelfth of the step over it).
                let ridden = stored.place_height(&g, e, s, q).expect("ridden");
                let mesh = stored.place_surface(&g, 0).expect("drawn");
                assert_eq!(Some(ridden), mesh.height_at(q), "edge {e} at {s}");
                assert!(
                    (ridden - drawn).abs() < 1e-2,
                    "edge {e} at {s}: {ridden} vs {drawn}, member {i} {m:?}, members {:?}",
                    rec.members
                );
                n += 1;
            }
            s += 0.37;
        }
    }
    assert!(n > 50, "{n}");
}

/// Whether the place the junction set rides at `q` on edge `e` is `pi`.
fn place_on_is(js: &JunctionSet, g: &RoadGraph, e: usize, s: f64, q: P2, pi: usize) -> bool {
    js.place_runs(e)
        .iter()
        .filter(|r| s >= r.s0 - 1e-6 && s <= r.s1 + 1e-6)
        .count()
        <= 1
        && js.place_runs(e).iter().any(|r| r.place == pi)
        && js
            .place_surface(g, pi)
            .is_some_and(|m| m.height_at(q).is_some())
}

// --- W2c (2b-4): the solved T drawn -----------------------------------------------

/// The solved T as the renderer draws it: the ridden height is the drawn
/// mesh's at every point of the place, the mesh has no crack, every strip
/// ends on its mouth row at the place's height there (no gap, no
/// overlap), and the junction's own surface rules are off for the ends
/// inside it.
#[test]
fn the_solved_t_is_drawn_as_ridden_and_its_strips_end_at_the_mouths() {
    use ocw_world::junction::section::{JunctionIndex, read_junctions, write_junctions};
    let (g, js, _, rec, _) = solved_t();
    let mut index = JunctionIndex::of_set(&g, &js, 0);
    index.places = vec![rec.clone()].into();
    let mut b = Vec::new();
    write_junctions(&index, &mut b);
    let stored =
        JunctionSet::with_index(&g, Some(std::sync::Arc::new(read_junctions(&b).unwrap())));
    let mesh = stored.place_surface(&g, 0).expect("drawn");
    // No crack: every inner edge between two triangles.
    let mut edges: std::collections::HashMap<(u32, u32), usize> = std::collections::HashMap::new();
    for t in &mesh.triangles {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            *edges.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    assert!(edges.values().all(|&c| c <= 2));
    // Ridden = drawn on every member's band.
    let mut n = 0;
    for m in &rec.members {
        let e = m.edge as usize;
        let mut s = f64::from(m.s0);
        while s <= f64::from(m.s1) {
            let c = along(&g, e, s);
            for off in [-1.5, 0.0, 1.1] {
                let ed = &g.edges[e];
                let d = sub(ed.points[1], ed.points[0]);
                let l = (d[0] * d[0] + d[1] * d[1]).sqrt();
                let q = [c[0] - d[1] / l * off, c[1] + d[0] / l * off];
                if let Some(h) = stored.place_height(&g, e, s, q) {
                    assert_eq!(Some(h), mesh.height_at(q), "edge {e} at {s}");
                    n += 1;
                }
            }
            s += 0.29;
        }
    }
    assert!(n > 100, "{n}");
    // The strips end on the mouth rows.
    for (ei, strip) in ocw_world::junction::fixtures::strips(&g) {
        assert!(stored.end_in_place(&g, ei, 0) || stored.end_in_place(&g, ei, 1));
        let pieces = stored
            .shape_strip_pieces(&g, ei, &strip.points, strip.width_m / 2.0)
            .expect("cut");
        assert_eq!(pieces.len(), 1, "edge {ei}");
        let p = &pieces[0];
        let run = stored.place_runs(ei)[0];
        let ed = &g.edges[ei];
        let cum = ocw_world::junction::cumulative_lengths(&ed.points);
        let end = if p.junction_end[0] {
            p.rows[0]
        } else {
            p.rows[p.rows.len() - 1]
        };
        let mouth = rec
            .mouths
            .iter()
            .find(|m| m.edges.contains(&(ei as u32)))
            .expect("a mouth");
        let (m0, m1) = (rec.at(mouth.row[0]), rec.at(mouth.row[1]));
        for c in end {
            let q = [f64::from(c[0]), f64::from(c[2])];
            // On the row's line …
            let ab = sub(m1, m0);
            let cr = (ab[0] * (q[1] - m0[1]) - ab[1] * (q[0] - m0[0])).abs()
                / (ab[0] * ab[0] + ab[1] * ab[1]).sqrt();
            assert!(cr < 1e-3, "edge {ei}: {cr} off the row");
            // … at the place's height there.
            let h = mesh.height_at(q).expect("on the place");
            assert!(
                (f64::from(c[1]) - h).abs() < 2e-3,
                "edge {ei}: {} vs {h}",
                c[1]
            );
        }
        // Nothing of the strip inside the run.
        for q in &p.points {
            let (s, _) =
                ocw_world::junction::placed::station(ed, &cum, [f64::from(q[0]), f64::from(q[2])]);
            assert!(s <= run.s0 + 1e-3 || s >= run.s1 - 1e-3, "edge {ei} at {s}");
        }
    }
}

/// The cliffs of a package's stored places (spec 4.8.10 W2c, measured as
/// the cliff count did; run on a build machine: `OCW_PLACES_PKG=path cargo
/// test -p ocw-worldgen --release --lib cliffs_of_a_package -- --ignored
/// --nocapture`, `OCW_PLACES_NEAR=x,z;x,z` lists the places within 40 m
/// of those points): the places whose solved surface has a mesh edge rising
/// over the 0.3 m rule ([`PlaceSurface::steps`]).
#[test]
#[ignore = "needs a world package with places"]
fn cliffs_of_a_package() {
    let Ok(path) = std::env::var("OCW_PLACES_PKG") else {
        return;
    };
    let pkg = ocw_world::WorldPackage::from_bytes(&std::fs::read(path).unwrap()).unwrap();
    let g = pkg.graph.clone().unwrap();
    let js = JunctionSet::with_index(&g, pkg.junctions.as_ref().and_then(|j| j.index_for(&g)));
    let recs = js.stored_places();
    let mut worst: Vec<(f64, usize, ocw_world::junction::place::Step, usize)> = Vec::new();
    for (i, r) in recs.iter().enumerate() {
        let Some(f) = PlaceSurface::of(r) else {
            continue;
        };
        let st = f.steps();
        if let Some(s) = st.first() {
            worst.push((s.excess(), i, *s, st.len()));
        }
    }
    worst.sort_by(|a, b| b.0.total_cmp(&a.0));
    let over = |x: f64| worst.iter().filter(|w| w.2.dh > x).count();
    eprintln!(
        "cliffs: {} places stored, {} with a step over the rule ({} cliff edges); rise over 0.5 m {}, 1 m {}, 2 m {}",
        recs.len(),
        worst.len(),
        worst.iter().map(|w| w.3).sum::<usize>(),
        over(0.5),
        over(1.0),
        over(2.0)
    );
    for q in std::env::var("OCW_PLACES_NEAR")
        .unwrap_or_default()
        .split(';')
    {
        let v: Vec<f64> = q.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        if v.len() != 2 {
            continue;
        }
        let near: Vec<&(f64, usize, ocw_world::junction::place::Step, usize)> = worst
            .iter()
            .filter(|w| (recs[w.1].centre[0] - v[0]).hypot(recs[w.1].centre[1] - v[1]) < 40.0)
            .collect();
        eprintln!(
            "cliffs near ({:.1}, {:.1}): {} places with cliffs, {} cliff edges, worst rise {:.2} m",
            v[0],
            v[1],
            near.len(),
            near.iter().map(|w| w.3).sum::<usize>(),
            near.iter().map(|w| w.2.dh).fold(0.0, f64::max)
        );
    }
}

/// The roads pass (spec 4.7.3 Q7 (C)) takes each edge's dress from its OSM
/// dress, without tiles: the same as the strips give it after
/// `apply_road_dress` – a dressed road, an undressed one and a tunnel
/// (no strip: its class default even when OSM dresses it).
#[test]
fn side_dress_without_tiles_is_the_strips_dress() {
    let v = [
        [100.0, 100.0],
        [900.0, 100.0],
        [500.0, 100.0],
        [500.0, 1700.0],
        [100.0, 1500.0],
    ];
    let mut g = graph(
        &v,
        vec![
            road(&v, 0, 2, RoadClass::Residential, 6.0, 10.0),
            road(&v, 2, 1, RoadClass::Secondary, 7.0, 10.0),
            road(&v, 2, 3, RoadClass::Tertiary, 6.0, 10.0),
            road(&v, 3, 4, RoadClass::Residential, 5.0, 10.0),
        ],
    );
    g.edges[3].tunnel = true;
    let mut dressed = ocw_world::RoadDress::of_class(RoadClass::Residential, 6.0);
    dressed.sidewalk_m = [2.0, 1.5];
    dressed.kerb_m = 0.12;
    let mut tunnel = dressed.clone();
    tunnel.sidewalk_m = [3.0, 3.0];
    let edges = vec![
        Some(dressed),
        None,
        Some(ocw_world::RoadDress::default()),
        Some(tunnel),
    ];
    let mut pkg = crate::package::build_package("t", (47.0, 9.5), &g, |_, _| 0.0, 1000.0, 11, 0);
    crate::dress::apply_road_dress(&mut pkg, &g, &edges, &[]);
    let from_tiles = edge_dress(&pkg, &g);
    assert_eq!(side_dress(&g, &edges), from_tiles);
    assert_eq!(from_tiles[0].sidewalk_m, [2.0, 1.5]);
}

/// A ramp from the portal loops round and crosses the tunnel again on
/// the way up to a higher carriageway, like Carretera Este. The slip
/// lanes touch at both ends. Joining all five roads at one level gave
/// the bike an abrupt climb onto the upper lane at the tunnel entrance.
fn loop_ramp(rise: f64) -> RoadGraph {
    let v = [
        [0., 0.],
        [-40., -20.],
        [30., 10.],
        [80., -55.],
        [-140., 70.],
        [160., -100.],
    ];
    let mut ramp = Road::straight(&v, 0, 3, RoadClass::Trunk, 7.5, move |s| {
        2.0 + rise * (s / 120.).min(1.0)
    });
    ramp.points = vec![
        v[0],
        [15., 20.],
        [15., 40.],
        [0., 52.],
        [-20., 45.],
        [-28., 30.],
        [-20., 12.],
        [-8., 0.],
        v[3],
    ];
    let lane = |a, b, h| road(&v, a, b, RoadClass::Trunk, 7.5, 2.0 + h);
    let mut g = graph(
        &v,
        vec![
            ramp,
            lane(0, 1, 0.),
            lane(2, 0, 0.),
            lane(4, 3, rise),
            lane(3, 5, rise),
        ],
    );
    g.edges[1].tunnel = true;
    g
}

#[test]
fn the_ramp_and_the_tunnel_are_ridden_on_their_own_levels() {
    use ocw_world::RoadNetwork;
    use ocw_world::junction::section::JunctionIndex;
    use std::sync::Arc;

    for rise in [4.5, 7.] {
        let g = loop_ramp(rise);
        let mut index = JunctionIndex::of_set(&g, &JunctionSet::new(&g), 0);
        let (stored, _) =
            places_of_graph_in_blocks(&g, Arc::new(index.clone()), &side_dress(&g, &[]), None);
        // A lower junction and the two disconnected stretches on
        // either side of the upper crossing. The gap belongs to the strips.
        assert_eq!(stored.len(), 3);
        index.places = stored.into();
        let net = RoadNetwork::new(Arc::new(g)).with_junction_index(Some(Arc::new(index)));
        for (edge, from, to) in [(0, 125, 165), (1, 0, 10), (3, 125, 180)] {
            for i in from * 4..=to * 4 {
                let s = f64::from(i) / 4.0;
                let [x, y, z] = net.geometry(edge).point_at(s);
                let actual = net.surface_height(edge, s, [x, z]);
                assert!(
                    (actual - y).abs() < 0.001,
                    "edge {edge} at {s}: {actual} vs {y}"
                );
            }
        }
    }
}

#[test]
fn the_same_layout_at_grade_keeps_its_shared_surface() {
    let flat = run(&loop_ramp(0.0));
    assert_eq!(flat.levels, 0);
    assert_eq!(flat.places.len(), 1);
    let high = run(&loop_ramp(4.5));
    assert!(high.levels > 0);
    assert_eq!(high.places.len(), 3);
    let mut upper = Vec::new();
    for p in &high.places {
        let has = |edge| p.members.iter().any(|m| m.edge == edge);
        if has(1) {
            assert!(has(2) && !has(3) && !has(4));
        } else {
            assert!(has(3) && !has(2));
            let m = p.members.iter().find(|m| m.edge == 0).unwrap();
            upper.push((m.s0, m.s1));
        }
    }
    upper.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(upper.len(), 2);
    assert!(upper[0].1 < 146.5 && upper[1].0 > 146.5);
}

/// Two ordinary roads diverge at a steep fork. At 14 m the profiles
/// differ by 1.54 m, but only their estimated shoulders still overlap.
#[test]
fn the_shoulders_at_a_steep_fork_do_not_split_the_place() {
    let v = [[0.0, 0.0], [50., 0.], [48., 14.], [-50., 0.]];
    let lane = |a, b, grade: f64| {
        Road::straight(&v, a, b, RoadClass::Secondary, 4.5, move |s| {
            2.0 + grade * s
        })
    };
    // A hub without a planned junction surface, as on a minor street.
    let fork_graph = |rise| graph(&v, vec![lane(0, 1, 0.), lane(0, 2, rise), lane(3, 0, 0.)]);
    let g = fork_graph(0.11);
    // A structural layer still needs the full clearance test. At a
    // steeper fork the separation reaches beyond the shoulders too.
    assert!(group(&g, &[], |_| 1).levels > 0);
    assert!(group(&fork_graph(0.14), &[], |_| 0).levels > 0);
    let fork = group(&g, &[], |_| 0);
    assert_eq!(fork.levels, 0);
    assert_eq!(fork.places.len(), 1);
    let members = &fork.places[0].members;
    for edge in [0, 1] {
        assert!(
            members
                .iter()
                .any(|m| m.edge == edge && m.s0 == 0.0 && m.s1 > 19.0)
        );
    }
}

// Isolate the link graph from the surface fit. All three arms are 120 m.
fn three_arms(g: &RoadGraph) -> Ctx<'_> {
    Ctx {
        g,
        cum: g.edges.iter().map(|e| vec![0.0, e.length_m()]).collect(),
    }
}

#[test]
fn a_sample_pointing_into_a_cut_cannot_attach_to_a_distant_run() {
    let g = ocw_world::junction::fixtures::t_junction(RoadClass::Secondary, 0., 0.);
    let cx = three_arms(&g);
    let mut away = vec![vec![]; 3];
    let held = vec![vec![], vec![(47., 53.)], vec![]];
    let mut touches = vec![
        vec![
            (Partner::Hub(1), 20., 0.),
            (Partner::Edge(2), 50., 5.),
            (Partner::Hub(1), 80., 0.),
        ],
        vec![(Partner::Hub(0), 50., 0.)],
        vec![(Partner::Edge(0), 5., 50.), (Partner::Hub(0), 5., 0.)],
    ];
    let l = link_runs(&cx, 0, 4, &touches, &away);
    assert!(part_levels(
        &cx,
        &l,
        &[(0, 50., 1, 50.)],
        &held,
        &mut touches,
        &mut away
    ));
    // With no matching sample left at 50 m, the return link used to
    // attach to the arm at 20 m and connect the two hubs again.
    let after = link_runs(&cx, 0, 4, &touches, &away);
    assert_ne!(after.comp_of[&0], after.comp_of[&1]);
    assert_eq!(touches[2], [(Partner::Hub(0), 5., 0.)]);
}

#[test]
fn a_one_sided_sample_cannot_reach_through_a_cut() {
    let g = ocw_world::junction::fixtures::t_junction(RoadClass::Secondary, 0., 0.);
    let cx = three_arms(&g);
    let away = vec![vec![(47., 53.)], vec![], vec![]];
    // The projected point at 54 m is beyond the cut. Its nearest
    // surviving sample at 46 m belongs to the far side of the cut.
    let touches = vec![
        vec![(Partner::Hub(1), 46., 0.)],
        vec![(Partner::Hub(0), 50., 0.), (Partner::Edge(0), 50., 54.)],
        vec![],
    ];
    let l = link_runs(&cx, 0, 4, &touches, &away);
    assert_ne!(l.comp_of[&0], l.comp_of[&1]);
}

#[test]
fn a_level_crossing_in_a_gap_keeps_the_strip_between_runs_out_of_the_place() {
    let g = ocw_world::junction::fixtures::t_junction(RoadClass::Secondary, 0., 0.);
    let cx = three_arms(&g);
    for gap in [22., STRETCH_GAP_M, STRETCH_GAP_M + 0.1] {
        let held = vec![vec![], vec![(47., 53.)], vec![]];
        let mut away = vec![vec![]; 3];
        let mut touches = vec![
            vec![(Partner::Hub(0), 39., 0.), (Partner::Hub(0), 39. + gap, 0.)],
            vec![(Partner::Hub(0), 50., 0.)],
            vec![],
        ];
        for round in 0..2 {
            let l = link_runs(&cx, 0, 4, &touches, &away);
            let cut = part_levels(&cx, &l, &[(0, 50., 1, 50.)], &held, &mut touches, &mut away);
            assert_eq!(
                cut,
                gap <= STRETCH_GAP_M && round == 0,
                "gap {gap}, round {round}"
            );
        }
        assert_eq!(crosses(&away[0], 39., 39. + gap), gap <= STRETCH_GAP_M);
        assert!(away[1].is_empty());
    }
}

#[test]
fn both_held_arms_stay_and_ties_are_independent_of_sample_order() {
    let g = ocw_world::junction::fixtures::t_junction(RoadClass::Secondary, 0., 0.);
    let cx = three_arms(&g);
    for crossing in [(0, 50., 1, 50.), (1, 50., 0, 50.)] {
        for protected in [true, false] {
            let held = vec![if protected { vec![(50., 50.)] } else { vec![] }; 3];
            let mut away = vec![vec![]; 3];
            let mut touches = vec![vec![(Partner::Hub(0), 50., 0.)]; 3];
            let l = link_runs(&cx, 0, 4, &touches, &away);
            assert_eq!(
                part_levels(&cx, &l, &[crossing], &held, &mut touches, &mut away),
                !protected
            );
            assert!(away[0].is_empty());
            assert_eq!(away[1].is_empty(), protected);
        }
    }
}
