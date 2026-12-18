//! Riding through the gap of a "Road closed" barrier (spec 18D / 18L,
//! decided 2026-11-30: "the road closed barrier should be placed on the
//! road, but such that you can ride around if you want"): bots and
//! autodrive riders steer their line through the gap in the middle and
//! back, on wide, two-lane and narrow roads, in left-hand traffic too,
//! without touching a board or each other; the prediction rides the same
//! line.

use super::*;
use crate::collide::BODY_WIDTH_M;
use crate::prediction::Predictor;
use crate::traffic::live::{self, Dir, EdgeEvent, LiveKind};
use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};

/// A straight road along +x of three 300 m edges `width_m` wide.
fn road(width_m: f64, keep_left: bool) -> Arc<RoadNetwork> {
    let vertices: Vec<[f64; 2]> = (0..=3).map(|i| [f64::from(i) * 300.0, 0.0]).collect();
    let edges = (0..3)
        .map(|i| Edge {
            id: EdgeId(700 + i as u64),
            from: VertexId(i),
            to: VertexId(i + 1),
            points: vec![vertices[i as usize], vertices[i as usize + 1]],
            class: RoadClass::Secondary,
            name: None,
            width_m,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: i64::from(i),
            profile: Vec::new(),
        })
        .collect();
    let mut net = RoadNetwork::new(RoadGraph {
        vertices,
        edges,
        boundary_vertices: Default::default(),
    });
    net.keep_left = keep_left;
    Arc::new(net)
}

fn closed(edge: u32, dir: Dir) -> EdgeEvent {
    EdgeEvent {
        edge,
        dir,
        kind: LiveKind::Closed,
        speed_mps: None,
    }
}

/// The barriers of `events` on `net`, their gaps put in force.
fn close(net: &RoadNetwork, events: &[EdgeEvent]) -> Vec<live::ClosureSign> {
    assert!(net.set_closure_gates(live::closure_gates(net, events)));
    live::closure_signs(net, events)
}

/// Whether a rider at `lateral` (m right of the centreline, the edge's
/// forward frame) touches a board of `s`.
fn touches(s: &live::ClosureSign, lateral_fwd: f64) -> bool {
    let u = if s.forward { lateral_fwd } else { -lateral_fwd };
    let half = BODY_WIDTH_M / 2.0;
    s.boards
        .iter()
        .flatten()
        .any(|&(a, b)| u + half > a && u - half < b)
}

/// Rides a bot and an autodrive rider 40 m behind it over the road from
/// edge 0 to edge 2; returns, for each barrier, the riders' lateral
/// offsets (edge's forward frame) within a bike's length of it, and the
/// riders' offsets 200 m into edge 2 (past both barriers).
fn ride_through(net: Arc<RoadNetwork>, signs: &[live::ClosureSign]) -> (Vec<f64>, Vec<f64>) {
    let mut s = Session::free_ride(
        net.clone(),
        FreeRideStart {
            edge: 0,
            offset_m: 120.0,
            forward: true,
        },
    );
    s.set_collisions(true);
    let bot = s.add_bot("Bea Climber", 250.0);
    s.set_bot_power(bot, 250.0, true);
    let me = s.add_rider("Ada Rider", RiderProfile::default());
    s.apply_input(
        me,
        1,
        RiderInput {
            power_w: 180.0,
            ..Default::default()
        },
    );
    s.set_lateral_target(me, 1, 0.0);
    // The rider 50 m behind the bot on the line: one at a time through
    // the gap.
    let behind = s.rider_state(bot).unwrap().distance - 50.0;
    let line = ride::line(s.track(me), behind);
    let r = s.riders.get_mut(&me).unwrap();
    r.state = RiderState {
        distance: behind,
        speed: 8.0,
        lateral_offset: line,
        ..Default::default()
    };
    r.line_m = line;
    let mut at_barriers = Vec::new();
    let mut in_the_open = Vec::new();
    for _ in 0..(240.0 / SIM_DT) as u32 {
        s.step();
        for id in [bot, me] {
            let st = s.rider_state(id).unwrap();
            let Some((e, fwd, along)) = s.path(id).unwrap().locate(st.distance) else {
                continue;
            };
            assert!(fwd, "rides east");
            assert!(!s.riders[&id].scraping, "{id:?} scraped at {e} {along:.0}");
            for b in signs {
                let g = b.gate(&net);
                if g.edge == e && (along - g.along_m).abs() <= crate::collide::BODY_LENGTH_M / 2.0 {
                    assert!(
                        !touches(b, st.lateral_offset),
                        "{id:?} touches the barrier at {along:.1} on a {} m road: {:.2}",
                        net.edge(e).width_m,
                        st.lateral_offset
                    );
                    at_barriers.push(st.lateral_offset);
                }
            }
            if e == 2 && (along - 200.0).abs() < 2.0 {
                in_the_open.push(st.lateral_offset);
            }
        }
        let st = s.rider_state(me).unwrap();
        if s.path(me)
            .unwrap()
            .locate(st.distance)
            .is_some_and(|(e, _, a)| e == 2 && a > 220.0)
        {
            break;
        }
    }
    assert_eq!(s.collision_stats().contacts, 0, "no contact");
    (at_barriers, in_the_open)
}

#[test]
fn bots_and_autodrive_ride_through_the_gap_of_a_closure_both_ways() {
    for keep_left in [false, true] {
        for width in [14.0, 7.0, 3.5] {
            let net = road(width, keep_left);
            // Edge 1 closed both ways: a barrier where it starts (entered
            // from edge 0) and one where it ends (entered from edge 2),
            // passed from behind.
            let signs = close(&net, &[closed(1, Dir::Both)]);
            assert_eq!(signs.len(), 2);
            let (at, open) = ride_through(net.clone(), &signs);
            // Both riders at both barriers.
            assert!(
                at.len() >= 4 * 8,
                "{keep_left} {width}: {} samples",
                at.len()
            );
            for l in &at {
                assert!(
                    l.abs() <= 0.8 - BODY_WIDTH_M / 2.0,
                    "{keep_left} {width}: {l}"
                );
            }
            // Away from the barriers: back on the line, on the driving side.
            let line = ocw_world::riding_line::RoadLayout::of_edge(net.edge(0), keep_left).line();
            assert!(!open.is_empty());
            for l in &open {
                assert!((l - line).abs() < 0.1, "{keep_left} {width}: {l} vs {line}");
            }
        }
    }
}

#[test]
fn a_one_way_closure_leaves_the_open_half_and_the_riders_pass_on_their_side() {
    let net = road(7.0, false);
    let signs = close(&net, &[closed(1, Dir::Forward)]);
    assert_eq!(signs.len(), 1);
    let (at, _) = ride_through(net, &signs);
    assert!(!at.is_empty());
    // Right of the centre still (their own half), clear of the board.
    for l in &at {
        assert!(*l > -0.05 && *l <= 0.8 - BODY_WIDTH_M / 2.0, "{l}");
    }
}

#[test]
fn without_closures_the_line_is_untouched_and_lifting_them_frees_it() {
    let net = road(7.0, false);
    let path_line = |net: &Arc<RoadNetwork>| {
        let mut s = Session::free_ride(
            net.clone(),
            FreeRideStart {
                edge: 1,
                offset_m: 0.0,
                forward: true,
            },
        );
        let id = s.add_bot("Cy Slow", 100.0);
        let p = s.path(id).unwrap();
        let d = s.rider_state(id).unwrap().distance;
        (0..30)
            .map(|i| ride::line(p, d + f64::from(i)))
            .collect::<Vec<_>>()
    };
    let before = path_line(&net);
    close(&net, &[closed(1, Dir::Both)]);
    assert_ne!(path_line(&net), before);
    assert!(net.set_closure_gates(Default::default()));
    assert_eq!(path_line(&net), before);
}

#[test]
fn the_prediction_rides_the_servers_line_through_the_gap() {
    let net = road(7.0, false);
    close(&net, &[closed(1, Dir::Both)]);
    let mut s = Session::free_ride(
        net,
        FreeRideStart {
            edge: 0,
            offset_m: 200.0,
            forward: true,
        },
    );
    let me = s.add_rider("Ada Rider", RiderProfile::default());
    let input = RiderInput {
        power_w: 280.0,
        ..Default::default()
    };
    s.apply_input(me, 1, input);
    s.set_lateral_target(me, 1, 0.0);
    let mut p = Predictor::new(RiderProfile::default(), s.rider_state(me).unwrap());
    p.set_lateral_target(0.0);
    let (mut worst, mut through): (f64, f64) = (0.0, f64::MAX);
    for _ in 0..(60.0 / SIM_DT) as u32 {
        let path = s.path(me).unwrap().clone();
        s.step();
        p.step(&path, 280.0);
        let (a, b) = (s.rider_state(me).unwrap(), p.state());
        worst = worst.max((a.lateral_offset - b.lateral_offset).abs());
        worst = worst.max((a.distance - b.distance).abs());
        if path
            .locate(a.distance)
            .is_some_and(|(e, _, al)| e == 1 && (al - 6.0).abs() < 1.0)
        {
            through = through.min(0.8 - a.lateral_offset.abs());
        }
    }
    assert!(
        through >= BODY_WIDTH_M / 2.0,
        "passed {through:.2} m inside the gap's end"
    );
    assert!(worst < 1e-6, "server and prediction apart by {worst}");
}

/// A rider who has left the road's line (wild mode, spec 14 Phase 12 K3)
/// and rides at a board crashes into it as into any barrier; through the
/// gap the same rider passes.
#[test]
fn a_wild_rider_crashes_into_a_board_and_passes_the_gap() {
    use crate::collide::ContactKind;
    use ocw_world::obstacles::ObstacleKind;
    for (lateral, crashes) in [(2.0, true), (-2.0, true), (0.0, false)] {
        let net = road(7.0, false);
        close(&net, &[closed(1, Dir::Both)]);
        let mut s = Session::free_ride(
            net,
            FreeRideStart {
                edge: 0,
                offset_m: 270.0,
                forward: true,
            },
        );
        s.set_collisions(true);
        let id = s.add_rider("Gil Wild", RiderProfile::default());
        let d0 = s.rider_state(id).unwrap().distance;
        let at = s
            .path(id)
            .unwrap()
            .distance_of(1, true, live::SIGN_IN_M, d0)
            .expect("the barrier on the path");
        let r = s.riders.get_mut(&id).unwrap();
        r.solid = true;
        r.wild = true;
        r.steering = Steering::Lean(0.0);
        r.state = RiderState {
            distance: at - 6.0,
            lateral_offset: lateral,
            heading: 0.0,
            speed: 8.0,
            turn_curvature: 0.0,
        };
        for _ in 0..(1.5 / SIM_DT) as usize {
            s.step();
        }
        let crash = s.crash(id).map(|c| c.kind);
        if crashes {
            assert_eq!(
                crash,
                Some(ContactKind::World(ObstacleKind::Barrier)),
                "{lateral}"
            );
        } else {
            assert_eq!(crash, None, "through the gap");
            assert!(s.rider_state(id).unwrap().distance > at + 2.0);
        }
    }
}
