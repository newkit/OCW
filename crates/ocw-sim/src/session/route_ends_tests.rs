//! Routes that start and end off the road (spec 2.7 *Off-road parts of a
//! route*, Q1 (b)): the riders' start formation stands on the terrain at
//! the GPX's first point, they ride onto the roads, and the finish is in
//! the field – after it a U-turn there and the way back to the road.

use ocw_world::graph_route::TRACK_WIDTH_M;
use ocw_world::{GraphRoute, RouteStep, TrackPoint, TrackStep};

use super::tests::grid_network;
use super::*;

/// The grid's top row (z = 0) from a car park 150 m south of it at
/// x = 450, onto the road at x = 450, east to x = 800, then off into the
/// field to (860, 140): a route that starts and ends off the road.
fn car_park_route(net: &RoadNetwork) -> GraphRoute {
    let edge = |a: u32, b: u32| {
        (0..net.graph().edges.len())
            .find(|&i| (net.edge(i).from.0, net.edge(i).to.0) == (a, b))
            .map(|i| net.edge(i).id)
            .unwrap()
    };
    let (e12, e23) = (edge(1, 2), edge(2, 3));
    let tp = |x: f64, z: f64| TrackPoint {
        x,
        z,
        y: None,
        surface: None,
    };
    GraphRoute {
        name: "Car park".into(),
        steps: vec![
            RouteStep::Track(TrackStep {
                points: vec![tp(450.0, 150.0), tp(452.0, 100.0), tp(450.0, 50.0)],
                from_edge: None,
                to_edge: Some((e12, 150.0)),
                trunks: Vec::new(),
            }),
            RouteStep::Edge {
                id: e12,
                from_m: 150.0,
                to_m: 300.0,
            },
            RouteStep::Edge {
                id: e23,
                from_m: 0.0,
                to_m: 200.0,
            },
            RouteStep::Track(TrackStep {
                points: vec![tp(820.0, 50.0), tp(840.0, 100.0), tp(860.0, 140.0)],
                from_edge: Some((e23, 200.0)),
                to_edge: None,
                trunks: Vec::new(),
            }),
        ],
        is_loop: false,
        off_road: Default::default(),
    }
}

fn xz(s: &Session, id: RiderId) -> [f64; 2] {
    let st = s.rider_state(id).unwrap();
    let p = s
        .track(id)
        .sample(st.distance)
        .offset_position(st.lateral_offset);
    [p[0], p[2]]
}

#[test]
fn riders_start_on_the_terrain_in_formation_and_finish_in_the_field() {
    let net = grid_network();
    let plan = Arc::new(car_park_route(&net).resolve(&net).unwrap());
    assert!(plan.starts_off_road() && plan.ends_off_road());
    assert_eq!(plan.route_tracks().len(), 2);
    assert_eq!(plan.return_track(), Some(2));
    let start = plan.start_point(&net);
    assert_eq!([start[0], start[2]], [450.0, 150.0]);
    assert_eq!(plan.start_width_m(&net), TRACK_WIDTH_M);
    let mut s = Session::route_ride(net.clone(), plan.clone());
    let riders: Vec<RiderId> = (0..6)
        .map(|i| s.add_rider(format!("Ada Rider {i}"), RiderProfile::default()))
        .collect();
    // The start formation stands on the off-road start (a 3 m track: one
    // or two abreast), in the car park's field, not on the road.
    let mut spots = Vec::new();
    for &id in &riders {
        let st = s.rider_state(id).unwrap();
        let p = s.path(id).unwrap();
        assert!(p.off_road_at(st.distance).is_some(), "{id:?} {st:?}");
        assert!(p.on_route_at(st.distance));
        assert!(
            st.lateral_offset.abs() < physics::lateral_limit(TRACK_WIDTH_M),
            "{st:?}"
        );
        let q = xz(&s, id);
        assert!(q[1] > 30.0 && (q[0] - 450.0).abs() < 5.0, "{q:?}");
        spots.push((st.distance, st.lateral_offset));
    }
    for (i, a) in spots.iter().enumerate() {
        for b in &spots[i + 1..] {
            assert!(
                (a.0 - b.0).abs() >= FORMATION_ROW_GAP_M - 1e-9 || (a.1 - b.1).abs() >= 1.0,
                "{a:?} {b:?}"
            );
        }
    }
    // The last row stands at the GPX's first point.
    let back = spots.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    assert_eq!(back, 0.0);
    // Bots stay on the roads: they start where the route reaches them.
    let bot = s.add_bot("Bea Climber", 200.0);
    let bd = s.rider_state(bot).unwrap().distance;
    assert!(s.path(bot).unwrap().off_road_at(bd).is_none());
    // Ride: onto the road, east, into the field to the finish.
    let me = riders[0];
    pedal(&mut s, me, 300.0);
    let mut on_road = false;
    let mut finished_at = None;
    let mut way_back = false;
    for t in 0..(200 * 50) {
        s.step();
        let st = s.rider_state(me).unwrap();
        let p = s.path(me).unwrap();
        way_back |= p
            .segments_from(0)
            .iter()
            .any(|g| matches!(g, Segment::Track(2)));
        if p.off_road_at(st.distance).is_none() && st.distance > 20.0 {
            on_road = true;
        }
        let pr = p.route_progress(st.distance).unwrap();
        if pr.finished && finished_at.is_none() {
            finished_at = Some((t, xz(&s, me)));
        }
        if finished_at.is_some_and(|(f, _)| t > f + 30 * 50) {
            break;
        }
    }
    assert!(on_road, "rode onto the road");
    let (_, at) = finished_at.expect("the route was ridden to its finish");
    // The finish is in the field at the GPX's last point.
    assert!(
        (at[0] - 860.0).abs() < 8.0 && (at[1] - 140.0).abs() < 8.0,
        "{at:?}"
    );
    // After it the rider turned and rode back towards the road, free.
    let q = xz(&s, me);
    let st = s.rider_state(me).unwrap();
    assert!(st.speed > 3.0, "still riding: {st:?}");
    assert!(q[1] < 135.0, "back towards the road: {q:?}");
    assert!(way_back, "the way back over the part");
}

fn pedal(s: &mut Session, id: RiderId, watts: f64) {
    s.apply_input(
        id,
        1,
        RiderInput {
            power_w: watts,
            ..Default::default()
        },
    );
}
