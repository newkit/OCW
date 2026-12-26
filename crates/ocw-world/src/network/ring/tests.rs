use std::sync::Arc;

use super::*;
use crate::graph::{BikeAccess, RoadGraph};
use crate::graph_route::RoutePlan;
use crate::network::tests::graph;
use crate::path::{RidePath, Segment};

/// The ring's radius (m), as the Adlerkreisel's.
const R: f64 = 11.0;

/// A roundabout round (0, 0): an arm (edges 0 .. n, residential, 300 m,
/// "Arm k") leaving outwards at each of `at_deg` (0 = east, 90 = north,
/// ascending), then the ring's arcs (edges n .. 2n, all named "Ring",
/// one-way, primary), arc k from arm k on: counter-clockwise, or clockwise
/// for left-hand traffic.
fn roundabout(at_deg: &[f64], clockwise: bool) -> RoadGraph {
    let n = at_deg.len();
    let at = |r: f64, deg: f64| [r * deg.to_radians().cos(), -r * deg.to_radians().sin()];
    let mut v: Vec<[f64; 2]> = at_deg.iter().map(|&d| at(R, d)).collect();
    v.extend(at_deg.iter().map(|&d| at(R + 300.0, d)));
    let mut ends: Vec<(u32, u32)> = (0..n).map(|k| (k as u32, (k + n) as u32)).collect();
    let on = |k: usize| {
        if clockwise {
            (k + n - 1) % n
        } else {
            (k + 1) % n
        }
    };
    ends.extend((0..n).map(|k| (k as u32, on(k) as u32)));
    let mut g = graph(&v, &ends);
    for k in 0..n {
        g.edges[k].name = Some(format!("Arm {k}"));
        let e = &mut g.edges[n + k];
        e.name = Some("Ring".into());
        e.class = RoadClass::Primary;
        e.oneway = Oneway::Forward;
        let sweep = if clockwise {
            -(at_deg[k] - at_deg[on(k)]).rem_euclid(360.0)
        } else {
            (at_deg[on(k)] - at_deg[k]).rem_euclid(360.0)
        };
        let sweep = if sweep == 0.0 { 360.0 } else { sweep };
        let steps = (sweep.abs() / 10.0).ceil() as usize;
        e.points = (0..=steps)
            .map(|i| at(R, at_deg[k] + sweep * i as f64 / steps as f64))
            .collect();
        e.points[0] = v[k];
        e.points[steps] = v[on(k)];
    }
    g
}

const CROSS: [f64; 4] = [0.0, 90.0, 180.0, 270.0];

/// Makes the ring of a [`CROSS`] roundabout `by` times as wide.
fn widen(g: &mut RoadGraph, by: f64) {
    for e in &mut g.edges[4..] {
        for p in &mut e.points {
            *p = p.map(|x| x * by);
        }
    }
    for k in 0..4 {
        g.vertices[k] = g.vertices[k].map(|x| x * by);
        g.edges[k].points[0] = g.vertices[k];
    }
}

/// The arm a rider with no input leaves by, started on `edge`, within one
/// lap; `None`: still on the ring.
fn leaves_by(net: &Arc<RoadNetwork>, edge: usize, offset: f64, forward: bool) -> Option<usize> {
    let is_arc = |e: usize| net.edge(e).name.as_deref() == Some("Ring");
    let n = (0..net.graph().edges.len()).find(|&e| is_arc(e)).unwrap();
    let mut p = RidePath::start(net.clone(), edge, offset, forward, 0.0, 0);
    let lap = net.ring_of(n, true).expect("a ring").length_m;
    let to_ring = if edge < n { offset } else { 0.0 };
    let mut d = 0.0;
    while d <= to_ring + lap + 1.0 {
        p.extend(d, &mut |j| j.default);
        d += 1.0;
    }
    let mut on_ring = false;
    for s in p.segments_from(0) {
        let Segment::Edge { edge: e, .. } = s else {
            break;
        };
        if is_arc(e) {
            on_ring = true;
        } else if on_ring {
            return Some(e);
        }
    }
    None
}

/// Entered by arm `k` (ridden towards the ring from 100 m out).
fn entered_by(net: &Arc<RoadNetwork>, k: usize) -> Option<usize> {
    leaves_by(net, k, 100.0, false)
}

fn net(g: RoadGraph) -> Arc<RoadNetwork> {
    Arc::new(RoadNetwork::new(g))
}

#[test]
fn a_ring_is_found_in_the_graph() {
    for clockwise in [false, true] {
        let n = net(roundabout(&CROSS, clockwise));
        for e in 4..8 {
            let r = n.ring_of(e, true).expect("the ring");
            assert_eq!(r.edges.len(), 4);
            assert_eq!(r.edges[0], (e, true));
            assert!((r.length_m - 2.0 * std::f64::consts::PI * R).abs() < 0.5);
            assert!(r.centre[0].hypot(r.centre[1]) < 1e-6, "{:?}", r.centre);
            assert!(r.roundness > 0.98);
            assert!(n.ring_of(e, false).is_none(), "against it");
        }
        assert!(n.ring_of(0, true).is_none(), "an arm");
    }
}

/// What is no ring: a two-way loop, a long thin one-way loop (the two
/// carriageways of a road), one-way streets round a block, large or small.
#[test]
fn other_loops_are_no_ring() {
    let mut two_way = roundabout(&CROSS, false);
    for e in &mut two_way.edges[4..] {
        e.oneway = Oneway::No;
    }
    assert!(net(two_way).ring_of(4, true).is_none());
    // Straight on at each corner a street leads away.
    let block = |w: f64, h: f64| {
        let mut g = graph(
            &[
                [0.0, 0.0],
                [w, 0.0],
                [w, h],
                [0.0, h],
                [w + 200.0, 0.0],
                [w, h + 200.0],
                [-200.0, h],
                [0.0, -200.0],
            ],
            &[
                (0, 1),
                (1, 2),
                (2, 3),
                (3, 0),
                (1, 4),
                (2, 5),
                (3, 6),
                (0, 7),
            ],
        );
        for e in &mut g.edges[..4] {
            e.oneway = Oneway::Forward;
        }
        net(g)
    };
    assert!(block(150.0, 10.0).ring_of(0, true).is_none(), "thin");
    assert!(block(150.0, 150.0).ring_of(0, true).is_none(), "large");
    assert!(block(20.0, 20.0).ring_of(0, true).is_none(), "small");
}

/// A roundabout drawn as a long oval is a ring: a rider with no input
/// would circle on it.
#[test]
fn an_oval_that_would_be_circled_is_a_ring() {
    let mut g = roundabout(&CROSS, false);
    for e in &mut g.edges[4..] {
        e.points.iter_mut().for_each(|p| p[0] *= 3.0);
    }
    for (k, v) in g.vertices.iter_mut().enumerate().take(4) {
        v[0] *= 3.0;
        g.edges[k].points[0] = *v;
    }
    let n = net(g);
    let r = n.ring_of(4, true).expect("circled");
    assert!(r.roundness < 0.7, "{}", r.roundness);
    for k in 0..4 {
        assert_eq!(entered_by(&n, k), Some((k + 2) % 4));
    }
}

/// The bug of 2026-12-25: every piece of the ring has the ring's name, so
/// rule 1 kept a rider with no input on it for ever. Entered from any arm,
/// they leave straight across.
#[test]
fn a_rider_with_no_input_leaves_straight_across() {
    for clockwise in [false, true] {
        let mut world = RoadNetwork::new(roundabout(&CROSS, clockwise));
        world.keep_left = clockwise;
        let world = Arc::new(world);
        for k in 0..4 {
            assert_eq!(entered_by(&world, k), Some((k + 2) % 4), "from arm {k}");
        }
    }
}

/// The road's own legs, one-way each and part of the ring's angle apart:
/// not back out the leg beside the entry, also where all roads have one
/// name.
#[test]
fn split_legs_are_one_road() {
    // East road: in at 20°, out at -20° (340°); west: in at 200°, out at
    // 160°; the legs of each meet 40 m out. North and south whole.
    let mut g = roundabout(&[20.0, 90.0, 160.0, 200.0, 270.0, 340.0], false);
    let mut join = |x: f64, legs: [usize; 2]| {
        let v = VertexId(g.vertices.len() as u32);
        g.vertices.push([x, 0.0]);
        for (i, e) in legs.into_iter().enumerate() {
            let from = g.vertices[e];
            g.edges[e].points = vec![from, [x, 0.0]];
            g.edges[e].to = v;
            // In first: ridden towards the ring.
            g.edges[e].oneway = [Oneway::Backward, Oneway::Forward][i];
            g.edges[e].name = Some("Main Road".into());
        }
    };
    join(50.0, [0, 5]);
    join(-50.0, [3, 2]);
    // The road goes on from where its legs meet.
    for (i, x) in [450.0, -450.0].into_iter().enumerate() {
        let from = VertexId(12 + i as u32);
        let mut e = g.edges[0].clone();
        e.id = crate::graph::EdgeId(2000 + i as u64);
        e.osm_way = 2000 + i as i64;
        e.oneway = Oneway::No;
        e.points = vec![g.vertices[from.0 as usize], [x, 0.0]];
        (e.from, e.to) = (from, VertexId(14 + i as u32));
        g.vertices.push([x, 0.0]);
        g.edges.push(e);
    }
    let n = net(g);
    let from = |e: usize| leaves_by(&n, e, 30.0, false);
    assert_eq!(from(0), Some(2), "east to west");
    assert_eq!(from(3), Some(5), "west to east");
    assert_eq!(from(1), Some(4), "north to south");
    assert_eq!(from(4), Some(1), "south to north");
}

#[test]
fn the_same_road_is_followed_round_the_ring() {
    let mut g = roundabout(&CROSS, false);
    // From the south (3) the road turns off to the east (0), the first
    // exit; from there back to the south, the third.
    g.edges[0].name = g.edges[3].name.clone();
    let n = net(g);
    assert_eq!(entered_by(&n, 3), Some(0));
    assert_eq!(entered_by(&n, 0), Some(3));
    assert_eq!(entered_by(&n, 1), Some(3), "another road: straight across");
}

/// Started on the ring: the first exit of the highest road class.
#[test]
fn a_start_on_the_ring_leaves_by_the_main_road() {
    let mut g = roundabout(&CROSS, false);
    let n = net(g.clone());
    // All alike: the next one (arc 4 runs from arm 0 to arm 1).
    assert_eq!(leaves_by(&n, 4, 2.0, true), Some(1));
    assert_eq!(leaves_by(&n, 6, 2.0, true), Some(3));
    g.edges[0].class = RoadClass::Secondary;
    g.edges[3].class = RoadClass::Secondary;
    let n = net(g);
    for (arc, arm) in [(4, 3), (5, 3), (6, 3), (7, 0)] {
        assert_eq!(leaves_by(&n, arc, 2.0, true), Some(arm), "from arc {arc}");
    }
}

/// The pool rules 5 – 8 hold on the ring: no dead end, path or closed
/// road while another exit is there, entered or started on it.
#[test]
fn the_pool_rules_hold_on_a_ring() {
    let spoil: [fn(&mut Edge); 3] = [
        |e| e.dead_end_m = Some(300.0),
        |e| e.class = RoadClass::Path,
        |e| e.bike = BikeAccess::NoBicycles,
    ];
    for (i, spoil) in spoil.iter().enumerate() {
        // Across from arm 0 is arm 2 at 180°, arm 1 at 80° is the next.
        let mut g = roundabout(&[0.0, 80.0, 180.0, 270.0], false);
        spoil(&mut g.edges[2]);
        let n = net(g);
        assert_eq!(entered_by(&n, 0), Some(3), "case {i}: 90° off, not 100°");
        assert_eq!(leaves_by(&n, 5, 2.0, true), Some(3), "case {i}: started");
        // A closed road or a path the rider came by is no reason to turn
        // back out of it.
        let out = entered_by(&n, 2);
        assert!(out.is_some_and(|e| e != 2), "case {i}: {out:?}");
    }
    // Only a dead end and the road back: the dead end, as at any junction;
    // only a closed road and the road back: the road back (rule 7).
    let mut g = roundabout(&[0.0, 180.0], false);
    g.edges[1].dead_end_m = Some(300.0);
    assert_eq!(entered_by(&net(g.clone()), 0), Some(1));
    g.edges[1].bike = BikeAccess::NoBicycles;
    assert_eq!(entered_by(&net(g), 0), Some(0));
}

/// A ring at the end of a road: round it and back out.
#[test]
fn a_ring_with_a_single_exit_is_a_turning_place() {
    let n = net(roundabout(&[0.0], false));
    assert_eq!(entered_by(&n, 0), Some(0));
    assert_eq!(leaves_by(&n, 1, 2.0, true), Some(0));
}

/// A rider who chooses to stay on the ring past their exit leaves it by
/// the same rule afterwards; a chosen exit is taken as ever.
#[test]
fn choices_on_a_ring_hold() {
    let n = net(roundabout(&CROSS, false));
    let mut p = RidePath::start(n.clone(), 0, 30.0, false, 0.0, 0);
    let mut passed = 0;
    for d in 0..400 {
        p.extend(f64::from(d), &mut |j| {
            // Stay on the ring for its first ten vertices.
            passed += 1;
            if passed <= 10 {
                j.exits.iter().position(|e| e.edge >= 4).unwrap()
            } else {
                j.default
            }
        });
    }
    let edges: Vec<usize> = p.edges().collect();
    let arcs = edges[1..].iter().take_while(|&&e| e >= 4).count();
    assert!((11..=14).contains(&arcs), "{edges:?}");
    assert_eq!(edges[1 + arcs], 2, "straight across, a lap later");
    // The path says the same about the junctions it locked.
    for (j, _, taken, _) in p.junctions_locked().iter().skip(10) {
        assert_eq!(*taken, j.default);
    }
}

/// The path a client gets of a rider on the ring decides like the
/// server's, also when both dropped the road behind the rider.
#[test]
fn a_copied_path_leaves_by_the_same_exit() {
    let n = net(roundabout(&CROSS, false));
    let mut p = RidePath::start(n.clone(), 0, 300.0, false, 0.0, 0);
    p.extend(290.0, &mut |j| j.default);
    let copy = RidePath::from_segments(n, &p.segments_from(0), 0.0, 0).unwrap();
    let (a, b) = (p.next_junction().unwrap(), copy.next_junction().unwrap());
    assert_eq!(a.0, b.0);
}

/// A road that bends under its own name away from any ring keeps rule 1,
/// also where it is one-way and where one-way streets meet.
#[test]
fn a_bend_of_the_same_road_keeps_rule_1() {
    let mut g = graph(
        &[[-200.0, 0.0], [0.0, 0.0], [150.0, -150.0], [200.0, 0.0]],
        &[(0, 1), (1, 2), (1, 3)],
    );
    for e in &mut g.edges {
        e.oneway = Oneway::Forward;
    }
    g.edges[0].name = Some("Bend Street".into());
    g.edges[1].name = Some("Bend Street".into());
    let n = net(g);
    let j = n
        .junction(VertexId(1), Some((0, true)), [1.0, 0.0])
        .unwrap();
    assert_eq!(
        j.exits[j.default].edge, 1,
        "45 degrees left, not straight on"
    );
}

/// One closed piece of the ring opens no closed exit: a rider from an open
/// road never takes one by default, nor one who starts on such a ring.
#[test]
fn a_closed_piece_of_the_ring_opens_no_closed_exit() {
    let mut g = roundabout(&[0.0, 80.0, 180.0, 270.0], false);
    g.edges[2].bike = BikeAccess::NoBicycles;
    g.edges[2].class = RoadClass::Secondary;
    for closed_arc in 4..8 {
        let mut g = g.clone();
        g.edges[closed_arc].bike = BikeAccess::NoBicycles;
        let n = net(g);
        assert_eq!(entered_by(&n, 0), Some(3), "arc {closed_arc}: entered");
        for start in 4..8 {
            let out = leaves_by(&n, start, 2.0, true);
            assert!(
                out.is_some_and(|e| e != 2),
                "arc {closed_arc}, from {start}: {out:?}"
            );
        }
    }
    // On a closed road already: straight on along it (rule 7).
    g.edges[0].bike = BikeAccess::NoBicycles;
    assert_eq!(entered_by(&net(g), 0), Some(2));
}

/// A roundabout of one-way cycleways is left too.
#[test]
fn a_cycle_roundabout_is_a_ring() {
    for class in [RoadClass::Cycleway, RoadClass::Path] {
        let mut g = roundabout(&CROSS, false);
        g.edges.iter_mut().for_each(|e| e.class = class);
        let n = net(g);
        for k in 0..4 {
            assert_eq!(entered_by(&n, k), Some((k + 2) % 4), "{class:?} arm {k}");
            assert!(leaves_by(&n, 4 + k, 2.0, true).is_some(), "{class:?}");
        }
    }
}

/// A one-way cycleway that leaves a road's ring on the inside does not
/// hide the ring.
#[test]
fn a_cycleway_off_the_ring_does_not_hide_it() {
    let mut g = roundabout(&CROSS, false);
    let mut e = g.edges[1].clone();
    e.id = crate::graph::EdgeId(3000);
    e.osm_way = 3000;
    e.class = RoadClass::Cycleway;
    e.oneway = Oneway::Forward;
    e.to = VertexId(g.vertices.len() as u32);
    g.vertices.push([0.0, 0.0]);
    e.points = vec![g.vertices[1], [0.0, 0.0]];
    g.edges.push(e);
    let n = net(g);
    assert_eq!(n.ring_of(4, true).expect("the ring").edges.len(), 4);
    assert_eq!(entered_by(&n, 0), Some(2));
}

/// An OSM way that covers a piece of the ring and runs out along a one-way
/// exit does not hide a ring a rider would circle on.
#[test]
fn a_way_running_off_the_ring_does_not_hide_it() {
    for clockwise in [false, true] {
        let mut g = roundabout(&CROSS, clockwise);
        widen(&mut g, 2.5);
        // Into arm 1 from the arc that ends there.
        let arc = if clockwise { 6 } else { 4 };
        g.edges[1].osm_way = g.edges[arc].osm_way;
        g.edges[1].oneway = Oneway::Forward;
        let n = net(g);
        for e in 4..8 {
            let r = n.ring_of(e, true).expect("the ring");
            assert_eq!(r.edges.len(), 4, "from {e}");
        }
        for k in [0, 2, 3] {
            let across = [2, 3, 0, 1][k];
            assert_eq!(entered_by(&n, k), Some(across), "from arm {k}");
        }
    }
}

/// A one-way loop that hangs on a straight road (a turning loop, a
/// crescent) does not pull the rider off it; a road that only crosses the
/// island goes round the ring.
#[test]
fn a_loop_beside_a_straight_road_is_passed() {
    // The road runs west – east through the ring's southernmost vertex;
    // side streets leave the loop at the east, north and west.
    let mut g = roundabout(&CROSS, false);
    widen(&mut g, 4.0);
    let [x, z] = g.vertices[3];
    // Arm 3 becomes the road's western half, edge 8 the eastern.
    g.vertices[7] = [x - 300.0, z];
    g.edges[3].points = vec![[x, z], [x - 300.0, z]];
    let mut east = g.edges[3].clone();
    east.id = crate::graph::EdgeId(3000);
    east.osm_way = 3000;
    east.name = Some("Another Name".into());
    east.to = VertexId(g.vertices.len() as u32);
    east.points = vec![[x, z], [x + 300.0, z]];
    g.vertices.push([x + 300.0, z]);
    g.edges.push(east);
    let past = |g: &RoadGraph, from: usize| {
        let mut p = RidePath::start(net(g.clone()), from, 100.0, false, 0.0, 0);
        p.extend(99.0, &mut |j| j.default);
        p.edges().nth(1)
    };
    assert_eq!(past(&g, 3), Some(8), "eastwards");
    assert_eq!(past(&g, 8), Some(3), "westwards");
    // Closed ahead: round the loop rather than onto it (rule 7).
    g.edges[8].bike = BikeAccess::NoBicycles;
    assert_eq!(past(&g, 3), Some(7), "onto the loop");
    // A way straight across the island is no road past the ring.
    let mut g = roundabout(&CROSS, false);
    let mut across = g.edges[0].clone();
    across.id = crate::graph::EdgeId(3000);
    across.osm_way = 3000;
    (across.from, across.to) = (VertexId(0), VertexId(2));
    across.points = vec![g.vertices[0], g.vertices[2]];
    g.edges.push(across);
    assert_eq!(entered_by(&net(g), 0), Some(2), "round the island");
}

/// A road that turns off sharply behind the ring is followed; the other
/// leg of a road with two one-way legs is not, also where they never meet.
#[test]
fn a_sharp_turn_of_the_same_road_is_not_the_way_back() {
    let mut g = roundabout(&[0.0, 35.0, 180.0], false);
    g.edges[1].name = g.edges[0].name.clone();
    assert_eq!(
        entered_by(&net(g.clone()), 0),
        Some(1),
        "the road turns off"
    );
    g.edges[0].oneway = Oneway::Backward;
    g.edges[1].oneway = Oneway::Forward;
    assert_eq!(entered_by(&net(g), 0), Some(2), "its own other leg");
}

/// Route mode: the planned exit wins over rule 0, also round the ring past
/// the exit across.
#[test]
fn a_planned_route_wins_on_a_ring() {
    let n = net(roundabout(&CROSS, false));
    // In from the east, past the exit across (arm 2) to the south (arm 3).
    let steps = vec![
        Segment::whole(&n, 0, false),
        Segment::whole(&n, 4, true),
        Segment::whole(&n, 5, true),
        Segment::whole(&n, 6, true),
        Segment::whole(&n, 3, true),
    ];
    let plan = Arc::new(RoutePlan::new(&n, "round", steps, false).unwrap());
    let mut p = RidePath::on_route(n.clone(), plan, 0.0, 0);
    let mut chosen = Vec::new();
    for d in 0..380 {
        p.extend(f64::from(d), &mut |j| {
            chosen.push(j.exits[j.default].edge);
            j.default
        });
    }
    let edges: Vec<usize> = p.edges().collect();
    assert_eq!(edges[..5], [0, 4, 5, 6, 3], "{chosen:?}");
}

const RULES: [RingExit; 4] = RingExit::ALL;

/// The arm a rider with no input and the setting `exit` leaves by, started
/// on `edge` with path step `step`, within one lap.
fn leaves_choosing(
    net: &Arc<RoadNetwork>,
    (exit, seed): (RingExit, u64),
    step: u64,
    (edge, offset, forward): (usize, f64, bool),
) -> Option<usize> {
    let rule = RingRule { exit, seed };
    let is_arc = |e: usize| net.edge(e).name.as_deref() == Some("Ring");
    let mut p = RidePath::start(net.clone(), edge, offset, forward, 0.0, step).with_ring_rule(rule);
    let arc = (0..net.graph().edges.len()).find(|&e| is_arc(e)).unwrap();
    let lap = net.ring_of(arc, true).expect("a ring").length_m;
    let end = lap + if is_arc(edge) { 0.0 } else { offset };
    let mut d = 0.0;
    while d <= end + 1.0 {
        p.extend(d, &mut |j| j.default);
        d += 1.0;
    }
    p.segments_from(0)
        .iter()
        .filter_map(|s| match s {
            Segment::Edge { edge, .. } => Some(*edge),
            _ => None,
        })
        .skip_while(|&e| !is_arc(e))
        .find(|&e| !is_arc(e))
}

/// Entered by arm `k` with the setting `exit`.
fn enters(net: &Arc<RoadNetwork>, exit: RingExit, k: usize) -> Option<usize> {
    leaves_choosing(net, (exit, 7), 0, (k, 100.0, false))
}

#[test]
fn the_choices_have_ids_and_straight_on_is_the_default() {
    assert_eq!(RingExit::default(), RingExit::Straight);
    for e in RULES {
        assert_eq!(RingExit::from_id(e.id()), Some(e));
    }
    assert_eq!(RingExit::from_id("left"), None);
}

/// Main road first: the highest class up to 45 degrees beside straight
/// across, not one further round; a small own road straight on gives way.
#[test]
fn the_main_road_is_taken_beside_straight_across() {
    let mut g = roundabout(&[0.0, 60.0, 90.0, 180.0, 270.0], false);
    g.edges[0].class = RoadClass::Primary;
    g.edges[1].class = RoadClass::Secondary;
    g.edges[2].class = RoadClass::Service;
    let n = net(g.clone());
    assert_eq!(enters(&n, RingExit::Straight, 4), Some(2), "straight on");
    assert_eq!(enters(&n, RingExit::MainRoad, 4), Some(1), "30 degrees on");
    // Equal classes: straight on again.
    g.edges[2].class = RoadClass::Secondary;
    assert_eq!(enters(&net(g.clone()), RingExit::MainRoad, 4), Some(2));
    // The rider's own road counts however far it turns.
    g.edges[0].name = g.edges[4].name.clone();
    let n = net(g.clone());
    assert_eq!(enters(&n, RingExit::MainRoad, 4), Some(0));
    g.edges[0].class = RoadClass::Track;
    let n = net(g);
    assert_eq!(enters(&n, RingExit::Straight, 4), Some(0), "the own road");
    assert_eq!(enters(&n, RingExit::MainRoad, 4), Some(2));
}

/// Without an exit near straight across, and for a start on the ring, the
/// main road is the same as straight on.
#[test]
fn the_main_road_falls_back_to_straight_on() {
    let mut g = roundabout(&[0.0, 170.0, 270.0], false);
    g.edges[0].class = RoadClass::Service;
    g.edges[1].class = RoadClass::Track;
    let n = net(g);
    let straight = enters(&n, RingExit::Straight, 2);
    assert_eq!(straight, Some(1));
    assert_eq!(enters(&n, RingExit::MainRoad, 2), straight);
    let mut g = roundabout(&CROSS, false);
    g.edges[2].class = RoadClass::Secondary;
    let n = net(g);
    for arc in 4..8 {
        let on = |exit| leaves_choosing(&n, (exit, 0), 0, (arc, 1.0, true));
        assert_eq!(on(RingExit::Straight), Some(2));
        assert_eq!(on(RingExit::MainRoad), Some(2));
    }
}

#[test]
fn the_first_exit_is_the_next_one_in_riding_direction() {
    for clockwise in [false, true] {
        let n = net(roundabout(&CROSS, clockwise));
        let next = |k: usize| (k + if clockwise { 3 } else { 1 }) % 4;
        for k in 0..4 {
            assert_eq!(enters(&n, RingExit::First, k), Some(next(k)));
            let on = leaves_choosing(&n, (RingExit::First, 0), 0, (4 + k, 1.0, true));
            assert_eq!(on, Some(next(k)), "started on arc {k}");
        }
    }
}

/// Another road at the entry's own vertex: on the side the ring leads to it
/// is the first exit, on the other side the last.
#[test]
fn a_road_beside_the_entry_is_the_first_or_the_last_exit() {
    for (x, first) in [(200.0, 8), (-200.0, 0)] {
        let mut g = roundabout(&CROSS, false);
        let mut e = g.edges[3].clone();
        e.id = crate::graph::EdgeId(9_000);
        e.osm_way = 9_000;
        e.name = Some("Beside".into());
        let end = [x, R + 200.0];
        e.to = VertexId(g.vertices.len() as u32);
        *e.points.last_mut().unwrap() = end;
        g.vertices.push(end);
        g.edges.push(e);
        let mut p = RidePath::start(net(g), 3, 100.0, false, 0.0, 0).with_ring_rule(RingRule {
            exit: RingExit::First,
            seed: 0,
        });
        for d in 0..160 {
            p.extend(f64::from(d), &mut |j| j.default);
        }
        let out = p.segments_from(1).into_iter().find_map(|s| match s {
            Segment::Edge { edge, .. } if !(4..8).contains(&edge) => Some(edge),
            _ => None,
        });
        assert_eq!(out, Some(first), "a road at x {x}");
    }
}

/// Every choice keeps to the pool: open, live, no path, not back – and
/// leaves the ring from every road and every piece of it.
#[test]
fn every_choice_keeps_to_the_good_exits() {
    let blocked: [fn(&mut Edge); 3] = [
        |e| e.dead_end_m = Some(300.0),
        |e| e.class = RoadClass::Path,
        |e| e.bike = BikeAccess::NoBicycles,
    ];
    for block in blocked {
        let mut g = roundabout(&CROSS, false);
        block(&mut g.edges[0]);
        block(&mut g.edges[1]);
        let n = net(g);
        for exit in RULES {
            for seed in 0..20 {
                let from_south = leaves_choosing(&n, (exit, seed), 0, (3, 100.0, false));
                assert_eq!(from_south, Some(2), "{exit:?}: the only good exit");
                for arc in 4..8 {
                    let on = leaves_choosing(&n, (exit, seed), 0, (arc, 1.0, true));
                    assert!(matches!(on, Some(2 | 3)), "{exit:?} from arc {arc}: {on:?}");
                }
            }
        }
    }
    // Nothing else left: back out, whatever the choice.
    let n = net(roundabout(&[0.0], false));
    for exit in RULES {
        assert_eq!(enters(&n, exit, 0), Some(0), "{exit:?}");
    }
}

/// Random: every good exit comes up, never the way back; the same rider at
/// the same visit always gets the same one, the next visit another draw.
#[test]
fn a_random_exit_is_drawn_from_the_seed_and_the_visit() {
    let n = net(roundabout(&CROSS, false));
    let draw = |seed, step| {
        leaves_choosing(&n, (RingExit::Random, seed), step, (3, 100.0, false))
            .expect("off the ring within a lap")
    };
    let mut by_visit = [0; 4];
    let mut by_seed = [0; 4];
    for k in 0..120 {
        assert_eq!(draw(5, k), draw(5, k));
        by_visit[draw(5, k)] += 1;
        by_seed[draw(k, 0)] += 1;
    }
    for c in [by_visit, by_seed] {
        assert_eq!(c[3], 0, "never back");
        assert!(c[..3].iter().all(|&n| n > 20), "{c:?}");
    }
    // The numbering of the roads in memory does not matter (a client holds
    // the blocks in another order).
    let mut g = roundabout(&CROSS, false);
    g.edges.reverse();
    let m = net(g);
    for k in 0..40 {
        let other = leaves_choosing(&m, (RingExit::Random, 5), k, (4, 100.0, false));
        assert_eq!(other, Some(7 - draw(5, k)), "visit {k}");
    }
}

/// A change on the ring waits for the next roundabout.
#[test]
fn a_changed_choice_holds_from_the_next_roundabout_on() {
    let first = RingRule {
        exit: RingExit::First,
        seed: 0,
    };
    let n = net(roundabout(&CROSS, false));
    let mut p = RidePath::start(n, 3, 60.0, false, 0.0, 0);
    p.extend(55.0, &mut |j| j.default);
    let on_ring = p.next_index() - 1;
    assert_eq!(on_ring, 1, "on the ring's first piece");
    p.set_ring_rule(first, on_ring);
    let mut d = 55.0;
    // Out to the north, round at its end and back onto the ring.
    while d < 60.0 + 600.0 + 100.0 {
        d += 1.0;
        p.extend(d, &mut |j| j.default);
    }
    let mut arms: Vec<usize> = p
        .segments_from(0)
        .iter()
        .filter_map(|s| match s {
            Segment::Edge { edge, .. } if *edge < 4 => Some(*edge),
            _ => None,
        })
        .collect();
    arms.dedup();
    assert_eq!(arms, [3, 1, 2], "straight on, then the first exit");
}

/// The path remembers the junction it ends at; a change of the setting
/// that holds there gives it another default (merge of 2026-12-26: it kept
/// the old one, so a rider who started on the ring or rejoined the ride
/// left by the exit of the setting before).
#[test]
fn a_change_moves_the_exit_of_the_junction_ahead() {
    let first = RingRule {
        exit: RingExit::First,
        seed: 0,
    };
    let taken = |p: &RidePath| {
        let (j, _) = p.next_junction().expect("a junction ahead");
        j.exits[j.default].edge
    };
    // The main road runs east to west: a start on the ring passes the north.
    let mut g = roundabout(&CROSS, false);
    g.edges[0].class = RoadClass::Secondary;
    g.edges[2].class = RoadClass::Secondary;
    let n = net(g);
    // Started on the ring, then changed; changed for the whole path (a
    // rejoin) on the ring's first piece after the arm.
    for ((edge, offset, forward), at, exit) in
        [((4, 0.5, true), 0.0, 1), ((3, 60.0, false), 55.0, 0)]
    {
        let mut p = RidePath::start(n.clone(), edge, offset, forward, 0.0, 0);
        p.extend(at, &mut |j| j.default);
        assert!(taken(&p) >= 4, "straight on: past arm {exit}");
        p.set_ring_rule(first, 0);
        assert_eq!(taken(&p), exit, "the first exit");
        for d in 0..30 {
            p.extend(at + f64::from(d), &mut |j| j.default);
        }
        assert!(
            p.edges().any(|e| e == exit),
            "ridden: {:?}",
            p.edges().collect::<Vec<_>>()
        );
        // The same for a rule set for the whole path at once.
        let mut q = RidePath::start(n.clone(), edge, offset, forward, 0.0, 0);
        q.extend(at, &mut |j| j.default);
        assert_eq!(taken(&q.with_ring_rule(first)), exit);
    }
}

#[test]
fn a_path_remembers_the_last_rules() {
    let rule = |seed| RingRule {
        exit: RingExit::Random,
        seed,
    };
    let mut r = RingRules::default();
    assert_eq!(r.at(9), RingRule::default());
    r.set(rule(1), 5);
    assert_eq!((r.at(4), r.at(5)), (RingRule::default(), rule(1)));
    // A later message for an earlier step replaces what came after it.
    r.set(rule(2), 3);
    assert_eq!(
        (r.at(2), r.at(3), r.latest()),
        (RingRule::default(), rule(2), rule(2))
    );
    for k in 0..100 {
        r.set(rule(k), 10 + k);
    }
    assert_eq!(r.0.len(), RULES_KEPT);
    assert_eq!((r.at(0), r.at(109)), (r.0[0].1, rule(99)));
}
