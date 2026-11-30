//! Tests of the live road events in the simulated traffic (spec 18E T13).

use ocw_world::RoadNetwork;
use ocw_world::geo::LocalProjection;
use ocw_world::graph::{Oneway, RoadClass};

use super::demand::{DemandTime, TrafficLevel};
use super::live::{self, Dir, EdgeEvent, GeoEvent, LiveKind};
use super::rules::{self, ClassRules, EdgeRule, EdgeRules};
use super::tests::{cfg, graph, grid};
use super::*;

fn ev(edge: usize, dir: Dir, kind: LiveKind) -> EdgeEvent {
    EdgeEvent {
        edge: edge as u32,
        dir,
        kind,
        speed_mps: None,
    }
}

fn two_lane_rule() -> EdgeRule {
    EdgeRule {
        oneway: Oneway::No,
        lanes: [2, 2],
        speed: 80.0 / 3.6,
        access: rules::Access::ALL,
        aadt: 9000.0,
        roundabout: false,
        rank: 6,
    }
}

#[test]
fn events_change_the_rules_of_their_edges() {
    let base = two_lane_rule();
    // A closure of one direction: no lanes that way, the other stays.
    let mut r = base;
    live::apply(&mut r, &ev(0, Dir::Forward, LiveKind::Closed));
    assert_eq!(r.lanes, [0, 2]);
    assert!(!r.allows(VehicleClass::Car, true) && r.allows(VehicleClass::Car, false));
    // Both: no motor vehicle at all.
    let mut r = base;
    live::apply(&mut r, &ev(0, Dir::Both, LiveKind::Closed));
    assert!(r.access.is_none() && r.lanes == [0, 0]);
    // Roadworks with a lane closed: one lane, 40 km/h.
    let mut r = base;
    live::apply(&mut r, &ev(0, Dir::Both, LiveKind::LaneClosed));
    assert_eq!(r.lanes, [1, 1]);
    assert!((r.speed * 3.6 - 40.0).abs() < 0.01);
    // … on a road of one lane a direction the lane stays (alternating).
    let mut one = base;
    one.lanes = [1, 1];
    live::apply(&mut one, &ev(0, Dir::Backward, LiveKind::Obstruction));
    assert_eq!(one.lanes, [1, 1]);
    assert!((one.speed * 3.6 - 30.0).abs() < 0.01);
    // A jam: the queue's speed and more demand.
    let mut r = base;
    live::apply(
        &mut r,
        &EdgeEvent {
            speed_mps: Some(live::JAM_STATIONARY_KMH / 3.6),
            ..ev(0, Dir::Forward, LiveKind::Jam)
        },
    );
    assert!(r.speed * 3.6 < 5.0);
    assert!((r.aadt - 9000.0 * live::JAM_DEMAND).abs() < 1e-6);
    // A limit never raises the road's own.
    let mut r = base;
    r.speed = 30.0 / 3.6;
    live::apply(
        &mut r,
        &EdgeEvent {
            speed_mps: Some(60.0 / 3.6),
            ..ev(0, Dir::Both, LiveKind::SpeedLimit)
        },
    );
    assert!((r.speed * 3.6 - 30.0).abs() < 0.01);
}

/// The grid world: 9 × 9 blocks of 150 m; the primary road along j = 4
/// (vertices 36 – 44) closed between i = 3 and i = 6.
fn closed_world() -> (RoadNetwork, Vec<usize>, Bubble) {
    let net = RoadNetwork::new(grid(9, 150.0));
    let find = |a: u32, b: u32| {
        net.graph()
            .edges
            .iter()
            .position(|e| (e.from.0, e.to.0) == (a, b))
            .expect("edge")
    };
    let closed: Vec<usize> = (3..6).map(|i| find(36 + i, 37 + i)).collect();
    let bubble = Bubble {
        center: [600.0, 600.0],
        radius: 550.0,
    };
    (net, closed, bubble)
}

#[test]
fn a_closure_keeps_every_vehicle_off_the_closed_part_for_an_hour() {
    let (net, closed, bubble) = closed_world();
    let mut sim = TrafficSim::new(&net, Box::new(ClassRules), cfg(11, 200, TrafficLevel::Busy));
    let time = DemandTime::weekday_at(17.0);
    let on_it = |sim: &TrafficSim| {
        sim.placements()
            .iter()
            .filter(|(e, _, _)| closed.contains(e))
            .count()
    };
    // Ten minutes of traffic, then the closure: the vehicles on it or
    // routed over it leave.
    let mut before = 0;
    for t in 0..3_000u32 {
        sim.step(&net, &[bubble], &[], &time.plus_seconds(t / 5));
        before = before.max(on_it(&sim));
    }
    assert!(before > 0, "the main road has traffic before");
    let events: Vec<EdgeEvent> = closed
        .iter()
        .map(|&e| ev(e, Dir::Both, LiveKind::Closed))
        .collect();
    sim.set_live(&events);
    sim.drain_events();
    assert_eq!(on_it(&sim), 0, "nothing left on the closed part");
    let mut routed = 0;
    for t in 0..18_000u32 {
        sim.step(&net, &[bubble], &[], &time.plus_seconds(600 + t / 5));
        if t % 25 == 0 {
            assert_eq!(on_it(&sim), 0, "tick {t}: a vehicle on the closed road");
        }
        for e in sim.drain_events() {
            match e {
                TrafficEvent::Spawn(p) => {
                    assert!(p.route.iter().all(|s| !closed.contains(&(s.edge as usize))));
                }
                TrafficEvent::Change(c) => {
                    assert!(
                        c.extend
                            .iter()
                            .all(|s| !closed.contains(&(s.edge as usize)))
                    );
                    routed += usize::from(!c.extend.is_empty());
                }
                TrafficEvent::Despawn { .. } => {}
            }
        }
    }
    assert!(routed > 50 && sim.len() > 20, "the traffic goes on");
    // Lifted: the statistics again, and the road fills.
    sim.set_live(&[]);
    assert_eq!(sim.rules(), sim.base_rules());
    let mut after = 0;
    for t in 0..3_000u32 {
        sim.step(&net, &[bubble], &[], &time.plus_seconds(4_200 + t / 5));
        after = after.max(on_it(&sim));
    }
    assert!(after > 0, "traffic on the main road again");
}

/// A straight primary road 2 km west to east (two edges of 1 km).
fn straight() -> RoadNetwork {
    RoadNetwork::new(graph(
        &[[0.0, 0.0], [1000.0, 0.0], [2000.0, 0.0]],
        &[(0, 1, RoadClass::Primary), (1, 2, RoadClass::Primary)],
    ))
}

/// The mean speed (m/s) and vehicles on edge `e` going forward, over 20
/// simulated minutes of busy traffic, with `events`.
fn measure(events: &[EdgeEvent], e: usize) -> (f64, f64) {
    let net = straight();
    let mut sim = TrafficSim::new(&net, Box::new(ClassRules), cfg(5, 100, TrafficLevel::Busy));
    sim.set_live(events);
    let bubble = Bubble {
        center: [1000.0, 0.0],
        radius: 1500.0,
    };
    let time = DemandTime::weekday_at(17.5);
    let (mut v, mut n, mut samples) = (0.0, 0usize, 0usize);
    for t in 0..12_000u32 {
        sim.step(&net, &[bubble], &[], &time.plus_seconds(t / 10));
        if t >= 3_000 && t % 50 == 0 {
            samples += 1;
            for view in sim.views(&net) {
                if view.edge == e && view.forward {
                    v += view.speed;
                    n += 1;
                }
            }
        }
    }
    (v / n.max(1) as f64, n as f64 / samples as f64)
}

#[test]
fn roadworks_and_jams_lower_the_speeds_on_their_edges() {
    let (free_v, free_n) = measure(&[], 1);
    let works = [ev(1, Dir::Forward, LiveKind::LaneClosed)];
    let (works_v, _) = measure(&works, 1);
    let jam = [EdgeEvent {
        speed_mps: Some(live::JAM_QUEUING_KMH / 3.6),
        ..ev(1, Dir::Forward, LiveKind::Jam)
    }];
    let (jam_v, jam_n) = measure(&jam, 1);
    assert!(free_v > 15.0, "free flow at about the limit: {free_v:.1}");
    assert!(
        works_v < 13.0 && works_v < 0.7 * free_v,
        "roadworks at 40 km/h: {works_v:.1}"
    );
    assert!(jam_v < 3.5, "the reported jam at queuing speed: {jam_v:.1}");
    assert!(
        jam_n > 2.0 * free_n,
        "denser in the jam: {jam_n:.1} against {free_n:.1}"
    );
}

#[test]
fn records_map_onto_the_roads_between_their_points() {
    let net = RoadNetwork::new(grid(9, 150.0));
    let r: Vec<EdgeRule> = (0..net.graph().edges.len())
        .map(|e| ClassRules.edge_rule(&net, e))
        .collect();
    let origin = (28.30, -16.50);
    let p = LocalProjection::new(origin.0, origin.1);
    let at = |x: f64, z: f64| p.unproject([x, z]);
    let find = |a: u32, b: u32| {
        net.graph()
            .edges
            .iter()
            .position(|e| (e.from.0, e.to.0) == (a, b))
            .expect("edge") as u32
    };
    // Along j = 4 from x = 460 to x = 890, eastbound only: the edges
    // 3 → 4 … 5 → 6 forward.
    let g = GeoEvent {
        kind: LiveKind::Closed,
        speed_kmh: None,
        road: "TF-1".into(),
        from: at(460.0, 605.0),
        to: Some(at(890.0, 595.0)),
        length_m: Some(400.0),
        one_direction: true,
        bearing_deg: None,
    };
    let edges = live::map_events(&net, &r, origin, std::slice::from_ref(&g))[0]
        .clone()
        .expect("mapped");
    let want: Vec<u32> = (3..6).map(|i| find(36 + i, 37 + i)).collect();
    assert_eq!(edges.iter().map(|e| e.edge).collect::<Vec<_>>(), want);
    assert!(edges.iter().all(|e| e.dir == Dir::Forward));
    // Westbound: the same edges backward.
    let west = GeoEvent {
        from: g.to.expect("to"),
        to: Some(g.from),
        ..g.clone()
    };
    let w = live::map_events(&net, &r, origin, &[west])[0]
        .clone()
        .expect("west");
    assert!(w.iter().all(|e| e.dir == Dir::Backward) && w.len() == 3);
    // A point with a bearing: its edge in that direction.
    let pt = GeoEvent {
        kind: LiveKind::Obstruction,
        to: None,
        bearing_deg: Some(270.0),
        ..g.clone()
    };
    let one = live::map_events(&net, &r, origin, &[pt])[0]
        .clone()
        .expect("point");
    assert_eq!((one.len(), one[0].dir), (1, Dir::Backward));
    // Far from every road: not mapped.
    let far = GeoEvent {
        from: at(5000.0, 5000.0),
        ..g.clone()
    };
    assert_eq!(
        live::map_events(&net, &r, origin, &[far])[0],
        Err(live::Unmapped::NoRoad)
    );
    // A speed limit below 10 km/h is not believed (nothing to do).
    let slow = GeoEvent {
        kind: LiveKind::SpeedLimit,
        speed_kmh: Some(2.0),
        ..g
    };
    assert_eq!(
        live::map_events(&net, &r, origin, &[slow])[0],
        Ok(Vec::new())
    );
}

/// A straight road west → east: vertices 0 (x 0) – 1 (x 100) – 2 (x 200)
/// – 3 (x 300), edges 0, 1, 2 (each from west to east), a side road at
/// vertex 1 going south (edge 3, to vertex 4).
fn line_net(keep_left: bool) -> RoadNetwork {
    let g = graph(
        &[
            [0.0, 0.0],
            [100.0, 0.0],
            [200.0, 0.0],
            [300.0, 0.0],
            [100.0, 100.0],
        ],
        &[
            (0, 1, RoadClass::Primary),
            (1, 2, RoadClass::Primary),
            (2, 3, RoadClass::Primary),
            (1, 4, RoadClass::Residential),
        ],
    );
    let mut net = RoadNetwork::new(g);
    net.keep_left = keep_left;
    net
}

/// The free gap of a barrier on the carriageway: from the boards (or the
/// road's edge) – what a rider has to pass, in the entering frame.
fn free_on_road(s: &live::ClosureSign, width_m: f64) -> (f64, f64) {
    let half = width_m / 2.0;
    (s.gap.0.max(-half), s.gap.1.min(half))
}

/// Every board and the gap of a barrier on a road `width_m` wide: the
/// boards stand on the carriageway (where it has room), never in the gap,
/// and the gap on the road is at least the minimum.
fn check_barrier(s: &live::ClosureSign, width_m: f64) {
    let half = width_m / 2.0;
    let (lo, hi) = free_on_road(s, width_m);
    assert!(
        hi - lo >= (live::CLOSURE_GAP_M).min(width_m) - 1e-9,
        "gap {lo}..{hi} on a {width_m} m road: {s:?}"
    );
    for (a, b) in s.boards.iter().flatten().copied() {
        assert!(b - a >= live::MIN_BOARD_M - 1e-9, "board {a}..{b}");
        // Not in the gap.
        assert!(
            b <= s.gap.0 + 1e-9 || a >= s.gap.1 - 1e-9,
            "board {a}..{b} in the gap {s:?}"
        );
        // On the carriageway: from the edge inwards (or, on a narrow
        // road, reaching past it onto the verge).
        assert!(a.abs() <= half + live::MIN_BOARD_M && b.abs() <= half + live::MIN_BOARD_M);
    }
    // The post stands on the first board.
    let (a, b) = s.boards[0].expect("a board on the side traffic keeps to");
    assert!(s.post > a && s.post < b);
}

#[test]
fn a_closure_both_ways_gets_a_barrier_on_the_road_at_each_end_with_a_gap() {
    let net = line_net(false);
    // Edges 1 and 2 closed both ways: one stretch from vertex 1 to 3.
    let events = [
        ev(1, Dir::Both, LiveKind::Closed),
        ev(2, Dir::Both, LiveKind::Closed),
    ];
    let signs = live::closure_signs(&net, &events);
    // Vertex 1 (traffic from edge 0 and the side road) → edge 1 eastwards;
    // vertex 3 is a dead end (nobody arrives): no barrier there; between
    // the two closed edges (vertex 2) none either.
    assert_eq!(signs.len(), 1, "{signs:?}");
    let s = signs[0];
    assert_eq!((s.edge, s.forward), (1, true));
    // 6 m in from vertex 1, on the road itself (its middle).
    let w = net.edge(1).width_m;
    let half = w / 2.0;
    assert!((s.centre[0] - (100.0 + live::SIGN_IN_M)).abs() < 1e-6);
    assert!(s.centre[2].abs() < 1e-6);
    // Its face looks west, at the traffic coming; its right is +z (x
    // east, z south).
    assert!((s.facing[0] + 1.0).abs() < 1e-9 && s.facing[1].abs() < 1e-9);
    assert!((s.right()[1] - 1.0).abs() < 1e-9);
    // Two boards from the edges, a gap of 1.6 m in the middle; the sign
    // over the right one, where the traffic comes.
    assert_eq!(s.boards[0], Some((0.8, half)));
    assert_eq!(s.boards[1], Some((-half, -0.8)));
    assert_eq!(s.gap, (-0.8, 0.8));
    assert!(s.post > 0.0 && s.post_foot()[2] > 0.0);
    check_barrier(&s, w);
    // The gate the riding line uses: the same gap along the edge.
    let g = s.gate(&net);
    assert_eq!(
        (g.edge, g.along_m, g.gap_fwd),
        (1, live::SIGN_IN_M, (-0.8, 0.8))
    );

    // The road goes on past vertex 3: a barrier at that end too, for the
    // westward direction; its first board on the right of westward travel
    // (−z).
    let g = graph(
        &[
            [0.0, 0.0],
            [100.0, 0.0],
            [200.0, 0.0],
            [300.0, 0.0],
            [400.0, 0.0],
        ],
        &[
            (0, 1, RoadClass::Primary),
            (1, 2, RoadClass::Primary),
            (2, 3, RoadClass::Primary),
            (3, 4, RoadClass::Primary),
        ],
    );
    let net = RoadNetwork::new(g);
    let signs = live::closure_signs(&net, &events);
    assert_eq!(
        signs
            .iter()
            .map(|s| (s.edge, s.forward))
            .collect::<Vec<_>>(),
        vec![(1, true), (2, false)]
    );
    let west = signs[1];
    assert!((west.centre[0] - (300.0 - live::SIGN_IN_M)).abs() < 1e-6);
    assert!(
        (west.facing[0] - 1.0).abs() < 1e-9,
        "faces east, the traffic"
    );
    assert!(
        west.post_foot()[2] < 0.0,
        "the sign right of westward travel"
    );
    // Its gate, in the edge's (eastward) frame: the same middle gap, 6 m
    // before the edge's end.
    let gate = west.gate(&net);
    assert!((gate.along_m - (100.0 - live::SIGN_IN_M)).abs() < 1e-9);
    assert_eq!(gate.gap_fwd, (-0.8, 0.8));
    assert_eq!(live::closure_gates(&net, &events).len(), 2);
}

#[test]
fn the_gap_stays_on_wide_two_lane_and_narrow_roads_and_left_hand_traffic_mirrors() {
    // Wide (four lanes), two lanes, a narrow lane, a track, a path: the
    // gap is always free; the boards shorter on narrow roads.
    for width in [14.0, 7.5, 5.0, 3.5, 3.0, 1.8] {
        for both in [true, false] {
            for keep_left in [false, true] {
                let live::BarrierLayout { boards, gap, post } =
                    live::barrier_layout(width, keep_left, both);
                let s = live::ClosureSign {
                    edge: 0,
                    forward: true,
                    centre: [0.0; 3],
                    facing: [-1.0, 0.0],
                    boards,
                    gap,
                    post,
                };
                check_barrier(&s, width);
                assert_eq!(boards[1].is_some(), both);
                // The sign on the side traffic keeps to.
                assert_eq!(post > 0.0, !keep_left, "{width} {both} {keep_left}");
            }
            // Left-hand traffic is the mirror image.
            let r = live::barrier_layout(width, false, both);
            let l = live::barrier_layout(width, true, both);
            let (rb, rg, rp) = (r.boards, r.gap, r.post);
            let (lb, lg, lp) = (l.boards, l.gap, l.post);
            let mirror = |b: Option<(f64, f64)>| b.map(|(a, b)| (-b, -a));
            assert_eq!(lb, [mirror(rb[0]), mirror(rb[1])]);
            assert_eq!(lg, (-rg.1, -rg.0));
            assert_eq!(lp, -rp);
        }
    }
    // Two lanes (7.5 m): the boards cover all but the 1.6 m in the middle.
    let live::BarrierLayout {
        boards: b, gap: g, ..
    } = live::barrier_layout(7.5, false, true);
    assert_eq!(b, [Some((0.8, 3.75)), Some((-3.75, -0.8))]);
    assert_eq!(g, (-0.8, 0.8));
    // Closed one way only: the open half stays free for the traffic
    // leaving; the gap reaches over it.
    let live::BarrierLayout {
        boards: b, gap: g, ..
    } = live::barrier_layout(7.5, false, false);
    assert_eq!(b, [Some((0.8, 3.75)), None]);
    assert_eq!(g, (-3.75, 0.8));
    // A 3 m track: boards of 0.7 m from the edges.
    let b = live::barrier_layout(3.0, false, true).boards;
    assert_eq!(b, [Some((0.8, 1.5)), Some((-1.5, -0.8))]);
    // A 1.8 m path: the whole road is the gap; the boards stand on the
    // verges, at their shortest.
    let live::BarrierLayout {
        boards: b, gap: g, ..
    } = live::barrier_layout(1.8, false, true);
    assert_eq!(b[0], Some((0.8, 0.8 + live::MIN_BOARD_M)));
    assert_eq!(g, (-0.8, 0.8));
}

#[test]
fn a_one_way_closure_is_signed_where_it_starts_and_left_hand_traffic_mirrors() {
    let events = [ev(1, Dir::Forward, LiveKind::Closed)];
    let right = live::closure_signs(&line_net(false), &events);
    assert_eq!(right.len(), 1);
    assert_eq!((right[0].edge, right[0].forward), (1, true));
    // One board, on the right of eastward travel (+z): the other half
    // stays open for the westward traffic.
    assert!(right[0].boards[1].is_none());
    assert!(right[0].post_foot()[2] > 0.0);
    let left = live::closure_signs(&line_net(true), &events);
    assert_eq!(left.len(), 1);
    assert!(
        (left[0].post_foot()[2] + right[0].post_foot()[2]).abs() < 1e-9,
        "the other half"
    );
    assert_eq!(left[0].centre, right[0].centre);
    let (a, b) = right[0].boards[0].unwrap();
    assert_eq!(left[0].boards[0], Some((-b, -a)));
    // Only the closed direction: the open eastward one gets no barrier.
    let back = live::closure_signs(&line_net(false), &[ev(1, Dir::Backward, LiveKind::Closed)]);
    assert_eq!(back.len(), 1);
    assert!(!back[0].forward);
    assert!((back[0].centre[0] - (200.0 - live::SIGN_IN_M)).abs() < 1e-6);
    // Its gate in the edge's frame: the board on the westward traffic's
    // right (−z = left of the edge's direction), the gap the rest.
    let g = back[0].gate(&line_net(false));
    let half = line_net(false).edge(1).width_m / 2.0;
    assert_eq!(g.gap_fwd, (-0.8, half));
}

#[test]
fn only_closures_get_signs_and_the_order_of_the_events_does_not_matter() {
    let net = line_net(false);
    let others = [
        ev(1, Dir::Both, LiveKind::Roadworks),
        ev(1, Dir::Both, LiveKind::Jam),
        ev(2, Dir::Forward, LiveKind::LaneClosed),
        ev(0, Dir::Both, LiveKind::Obstruction),
        ev(99, Dir::Both, LiveKind::Closed), // not on this graph: ignored
    ];
    assert!(live::closure_signs(&net, &others).is_empty());
    let a = [
        ev(3, Dir::Both, LiveKind::Closed),
        ev(1, Dir::Forward, LiveKind::Closed),
        ev(1, Dir::Forward, LiveKind::Closed),
    ];
    let mut b = a;
    b.reverse();
    let sa = live::closure_signs(&net, &a);
    assert_eq!(sa, live::closure_signs(&net, &b));
    // Edge 1 eastwards, the side road southwards from vertex 1 (its far
    // end, vertex 4, is a dead end).
    assert_eq!(
        sa.iter().map(|s| (s.edge, s.forward)).collect::<Vec<_>>(),
        vec![(1, true), (3, true)]
    );
    // A short edge: the barrier stays within its first half, and the
    // barriers of its two directions stand apart.
    let g = graph(
        &[[0.0, 0.0], [100.0, 0.0], [104.0, 0.0], [200.0, 0.0]],
        &[
            (0, 1, RoadClass::Primary),
            (1, 2, RoadClass::Primary),
            (2, 3, RoadClass::Primary),
        ],
    );
    let net = RoadNetwork::new(g);
    let s = live::closure_signs(&net, &[ev(1, Dir::Forward, LiveKind::Closed)]);
    assert!((s[0].centre[0] - 101.0).abs() < 1e-6);
    let s = live::closure_signs(&net, &[ev(1, Dir::Both, LiveKind::Closed)]);
    assert_eq!(s.len(), 2);
    assert!((s[0].centre[0] - s[1].centre[0]).abs() >= 2.0 - 1e-6);
}
