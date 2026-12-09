//! Places of carriageways (spec 4.8.10 W2c (2b-1)).

use super::*;
use std::collections::HashSet;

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
/// the split at vertex 14490 one place of three arms.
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
}
