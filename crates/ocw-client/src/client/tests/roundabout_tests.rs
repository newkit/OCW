//! A free ride with no input leaves a roundabout (spec 2.2.1 rule 0; the
//! bug of 2026-12-25: a rider who pressed nothing at the starts "Vaduz"
//! and "Andorra la Vella", which lie on a ring, circled there for ever),
//! through the client and the in-memory server.

use super::*;
use ocw_sim::FreeRideStart;
use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
use ocw_world::network::ring::RingExit;

/// The ring's radius (m) and the way round it.
const R: f64 = 11.0;
const LAP_M: f64 = 2.0 * std::f64::consts::PI * R;

/// The cross every test but the main road's rides: east, north, west,
/// south; west and east secondary.
const CROSS: [(f64, RoadClass); 4] = [
    (0.0, RoadClass::Secondary),
    (90.0, RoadClass::Residential),
    (180.0, RoadClass::Secondary),
    (270.0, RoadClass::Residential),
];

/// A roundabout ridden counter-clockwise round (0, 0) with `n` arms of
/// `arm_m` (edges 0 .. n, at these angles, 90 = north) and as many one-way
/// arcs named "Ring" (edges n .. 2n, arc k from arm k on).
fn roundabout_of(arms: &[(f64, RoadClass)], arm_m: f64) -> Arc<RoadNetwork> {
    let n = arms.len();
    let at = |r: f64, deg: f64| [r * deg.to_radians().cos(), -r * deg.to_radians().sin()];
    let mut vertices: Vec<[f64; 2]> = arms.iter().map(|a| at(R, a.0)).collect();
    vertices.extend(arms.iter().map(|a| at(R + arm_m, a.0)));
    let edge = |i: usize, from: usize, to: usize, points: Vec<[f64; 2]>| Edge {
        id: EdgeId(500 + i as u64),
        from: VertexId(from as u32),
        to: VertexId(to as u32),
        points,
        class: arms.get(i).map_or(RoadClass::Primary, |a| a.1),
        name: Some(if i < n {
            format!("Arm {i}")
        } else {
            "Ring".into()
        }),
        width_m: if i < n { 6.0 } else { 8.0 },
        bridge: false,
        tunnel: false,
        dead_end_m: None,
        boundary: false,
        oneway: if i < n { Oneway::No } else { Oneway::Forward },
        bike: Default::default(),
        osm_way: i as i64,
        profile: Vec::new(),
    };
    let mut edges: Vec<Edge> = (0..n)
        .map(|k| edge(k, k, k + n, vec![vertices[k], vertices[k + n]]))
        .collect();
    for k in 0..n {
        let to = (k + 1) % n;
        let sweep = (arms[to].0 - arms[k].0).rem_euclid(360.0);
        let mut points: Vec<[f64; 2]> = (0..=9)
            .map(|i| at(R, arms[k].0 + sweep / 9.0 * f64::from(i)))
            .collect();
        points[9] = vertices[to];
        edges.push(edge(n + k, k, to, points));
    }
    Arc::new(
        RoadNetwork::new(RoadGraph {
            vertices,
            edges,
            boundary_vertices: Default::default(),
        })
        .with_package_name("Roundabout"),
    )
}

/// Rides with no input from `start` until `past_m` further; client and
/// server beside each other all the way, no path of the client's replaced
/// under the rider. Returns the roads ridden, the client's and the
/// server's.
fn ride_with_no_input(start: FreeRideStart, past_m: f64) -> [Vec<usize>; 2] {
    let net = roundabout_of(&CROSS, 400.0);
    ride_choosing(net, start, past_m, RingExit::Straight, |_, _| {})
}

fn server_on(net: &Arc<RoadNetwork>, start: FreeRideStart) -> GameServer {
    GameServer::new(
        ocw_server::Course::FreeRide {
            net: net.clone(),
            start,
        },
        ServerConfig {
            bots: 0,
            start_m: 0.0,
            voice: None,
            air_seed: Some(4711),
            ..Default::default()
        },
    )
}

fn rider_on(net: &Arc<RoadNetwork>, name: &str, exit: RingExit) -> ClientCore {
    let mut c = ClientCore::free_ride(net.clone(), name, RiderProfile::default());
    c.set_roundabout_exit(exit);
    c
}

/// [`ride_with_no_input`] on `net` with the setting `exit`; `each` runs
/// before every step (the client, the server rider's distance).
fn ride_choosing(
    net: Arc<RoadNetwork>,
    start: FreeRideStart,
    past_m: f64,
    exit: RingExit,
    each: impl FnMut(&mut ClientCore, f64),
) -> [Vec<usize>; 2] {
    let h = Harness::with(server_on(&net, start), rider_on(&net, "Ada Rider", exit));
    ride_on(h, past_m, each)
}

fn ride_on(
    mut h: Harness,
    past_m: f64,
    mut each: impl FnMut(&mut ClientCore, f64),
) -> [Vec<usize>; 2] {
    let mut ridden = [Vec::new(), Vec::new()];
    let own = loop {
        h.ride(200.0, 0.02);
        if let Some(id) = h.client.rider_id() {
            break id;
        }
    };
    for _ in 0..(900 * 50) {
        let d = h.server.session().rider_state(own).unwrap().distance;
        each(&mut h.client, d);
        // What the apps' glue sends each frame: nothing was pressed, so
        // no choice goes out.
        while let Some(m) = h.client.roundabout_message() {
            h.send(&m);
        }
        h.ride(200.0, 0.02);
        if let Some(m) = h.client.turn_message() {
            h.send(&m);
        }
        let s = h.server.session().rider_state(own).unwrap();
        let c = h.client.predictor.state();
        assert!(
            (s.distance - c.distance).abs() < 1.5,
            "{} vs {}",
            s.distance,
            c.distance
        );
        let server_path = h.server.session().path(own).unwrap();
        let client_path = h.client.free.as_ref().unwrap().own.clone().unwrap();
        for (out, at) in ridden.iter_mut().zip([
            server_path.locate(s.distance),
            client_path.locate(c.distance),
        ]) {
            // Not on a road: the loop of a U-turn at an arm's end.
            let Some((edge, ..)) = at else { continue };
            if out.last() != Some(&edge) {
                out.push(edge);
            }
        }
        if s.distance.min(c.distance) > past_m {
            break;
        }
    }
    let m = &h.client.sync.meter;
    assert_eq!(m.large_corrections, 0, "largest {} m", m.max_correction_m);
    let st = h.client.sync_stats();
    assert_eq!(
        st.swerves + st.path_snaps + st.own_snapped,
        0,
        "no jump: {st:?}"
    );
    ridden
}

/// Started on the ring – as at a featured start on a roundabout – with no
/// input: off it within a lap, by the main road's first exit (from arc 4,
/// east to north, that is the west arm).
#[test]
fn a_start_on_a_roundabout_with_no_input_leaves_it_within_a_lap() {
    let start = FreeRideStart {
        edge: 4,
        offset_m: 3.0,
        forward: true,
    };
    let [server, client] = ride_with_no_input(start, LAP_M + 5.0);
    assert_eq!(server, [4, 5, 2], "the server's rider");
    assert_eq!(client, server, "the prediction");
}

/// Ridden in from the south: straight across, out to the north.
#[test]
fn a_roundabout_ridden_with_no_input_is_crossed_straight_on() {
    let start = FreeRideStart {
        edge: 3,
        offset_m: 60.0,
        forward: false,
    };
    let [server, client] = ride_with_no_input(start, 60.0 + LAP_M + 5.0);
    assert_eq!(server, [3, 7, 4, 1], "the server's rider");
    assert_eq!(client, server, "the prediction");
}

/// Five arms: east (primary), a secondary road 30 degrees beside north, a
/// service road north, west and south.
fn five_arms(arm_m: f64) -> Arc<RoadNetwork> {
    roundabout_of(
        &[
            (0.0, RoadClass::Primary),
            (60.0, RoadClass::Secondary),
            (90.0, RoadClass::Service),
            (180.0, RoadClass::Tertiary),
            (270.0, RoadClass::Residential),
        ],
        arm_m,
    )
}

const FROM_SOUTH: FreeRideStart = FreeRideStart {
    edge: 4,
    offset_m: 60.0,
    forward: false,
};

/// The roads from the south by each choice with one certain exit.
const BY_CHOICE: [(RingExit, &[usize]); 3] = [
    (RingExit::Straight, &[4, 9, 5, 6, 2]),
    (RingExit::MainRoad, &[4, 9, 5, 1]),
    (RingExit::First, &[4, 9, 0]),
];

/// The arms ridden, in order (no arcs of the ring).
fn arms(roads: &[usize], n: usize) -> Vec<usize> {
    let mut out: Vec<usize> = roads.iter().copied().filter(|&e| e < n).collect();
    out.dedup();
    out
}

/// Each choice (spec 2.2.1 Q2) takes its own exit, on the server and in the
/// prediction, with no correction.
#[test]
fn each_choice_takes_its_exit_on_the_server_and_in_the_prediction() {
    for (exit, roads) in BY_CHOICE {
        let [server, client] = ride_choosing(five_arms(400.0), FROM_SOUTH, 160.0, exit, |_, _| {});
        assert_eq!(server, roads, "{exit:?}: the server's rider");
        assert_eq!(client, server, "{exit:?}: the prediction");
    }
}

/// The choice is known before the first path: a start a few metres before
/// the ring and one on it, where the first exits lock at once.
#[test]
fn a_choice_holds_from_the_start_on() {
    let start = |edge, offset_m, forward| FreeRideStart {
        edge,
        offset_m,
        forward,
    };
    for (s, roads) in [
        (start(4, 3.0, false), [4, 9, 0].as_slice()),
        (start(9, 3.0, true), &[9, 0]),
    ] {
        let [server, client] = ride_choosing(five_arms(400.0), s, 90.0, RingExit::First, |_, _| {});
        assert_eq!(server, roads);
        assert_eq!(client, server);
    }
}

/// Random: over several visits the server and the prediction take the same
/// exits, not always the same one, and never straight back.
#[test]
fn random_exits_agree_and_vary() {
    let [server, client] = ride_choosing(
        five_arms(90.0),
        FROM_SOUTH,
        2200.0,
        RingExit::Random,
        |_, _| {},
    );
    assert_eq!(client, server, "the prediction");
    let out = arms(&server, 5);
    assert!(out.len() >= 8, "{out:?}");
    for w in server.windows(3) {
        assert!(!(w[0] == w[2] && w[1] >= 5), "straight back: {server:?}");
    }
    let mut kinds = out.clone();
    kinds.sort_unstable();
    kinds.dedup();
    assert!(kinds.len() >= 3, "varied: {out:?}");
}

/// The menu's row changes the setting during the ride, here on the ring:
/// this roundabout is left as before, the next one by the new choice.
#[test]
fn a_change_in_the_menu_holds_from_the_next_roundabout() {
    use crate::menu::pages::{Page, rows};
    use crate::settings::Settings;

    let (mut settings, _) = Settings::parse("").unwrap();
    let mut changed = false;
    let [server, client] = ride_choosing(
        five_arms(90.0),
        FROM_SOUTH,
        60.0 + 180.0 + 80.0,
        RingExit::Straight,
        |c, d| {
            if d < 66.0 || changed {
                return;
            }
            changed = true;
            for want in ["main road", "first exit"] {
                let row = rows(Page::RidingAids, &settings, &Default::default())
                    .into_iter()
                    .find(|r| r.label == "Roundabout exit, no key")
                    .expect("the row");
                let line = row.right.expect("a choice to the right");
                let (_, value) = line
                    .strip_prefix("set ")
                    .and_then(|l| l.split_once(' '))
                    .expect("a set line");
                settings.set("ride.roundabout_exit", value).unwrap();
                let exit = RingExit::from_id(value).unwrap();
                assert_eq!(exit.label(), want);
                c.set_roundabout_exit(exit);
            }
        },
    );
    assert!(changed);
    assert_eq!(client, server, "the prediction");
    // In from the south, out to the north, back in: the first exit after
    // the north is the west.
    assert_eq!(arms(&server, 5), [4, 2, 3]);
}

/// Two riders in one session, each with their own choice.
#[test]
fn riders_in_one_session_have_their_own_choice() {
    let net = five_arms(400.0);
    let mut h = Harness::with(
        server_on(&net, FROM_SOUTH),
        rider_on(&net, "Ada Rider", RingExit::First),
    );
    let conn = h.server.connect();
    let mut bea = rider_on(&net, "Bea Climber", RingExit::MainRoad);
    for m in h.server.handle(conn, &bea.hello()) {
        bea.on_server_message(&m, 0.0);
    }
    let ids = [h.client.rider_id().unwrap(), bea.rider_id().unwrap()];
    let mut roads = [Vec::new(), Vec::new()];
    for tick in 0..(60 * 50) {
        let now = h.time_s;
        if tick % 12 == 0 {
            for (c, conn) in [(&mut h.client, h.conn), (&mut bea, conn)] {
                if let Some(m) = c.on_device_event(power(200.0, now)) {
                    h.server.handle(conn, &m);
                }
            }
        }
        for m in h.server.tick() {
            h.client.on_server_message(&m, now);
            bea.on_server_message(&m, now);
        }
        for (to, m) in h.server.take_directed() {
            let c = if to == conn { &mut bea } else { &mut h.client };
            c.on_server_message(&m, now);
        }
        h.client.predict_step();
        bea.predict_step();
        h.time_s += ocw_core::SIM_DT;
        for (out, id) in roads.iter_mut().zip(ids) {
            let d = h.server.session().rider_state(id).unwrap().distance;
            let (edge, ..) = h.server.session().path(id).unwrap().locate(d).unwrap();
            if out.last() != Some(&edge) {
                out.push(edge);
            }
        }
    }
    assert_eq!(roads[0], [4, 9, 0], "Ada: the first exit");
    assert_eq!(roads[1], [4, 9, 5, 1], "Bea: the main road");
    for (c, id) in [(&h.client, ids[0]), (&bea, ids[1])] {
        let own = c.free.as_ref().unwrap().own.clone().unwrap();
        let theirs = h.server.session().path(id).unwrap();
        let edges = |p: &RidePath| p.edges().take(3).collect::<Vec<_>>();
        assert_eq!(edges(&own), edges(theirs));
        assert_eq!(c.sync.meter.large_corrections, 0);
    }
}

/// An older app names no choice, an older server knows none: straight on,
/// and the client predicts what that server does.
#[test]
fn an_older_app_or_server_means_straight_on() {
    let net = five_arms(400.0);
    let mut server = server_on(&net, FROM_SOUTH);
    let conn = server.connect();
    let mut client = rider_on(&net, "Ada Rider", RingExit::First);
    // The field and the message are lost on the way, as an older side
    // reads them.
    let Ok(C::Hello(mut hello)) = ocw_protocol::decode_client(&client.hello()) else {
        panic!("a hello");
    };
    assert_ne!(hello.roundabout_exit, 0, "this app says so");
    hello.roundabout_exit = 0;
    for m in server.handle(conn, &encode(&client_message(C::Hello(hello)))) {
        let m = match decode_server(&m) {
            Ok(S::Welcome(mut w)) => {
                assert!(w.roundabout_exits, "this server says so");
                w.roundabout_exits = false;
                encode(&ocw_protocol::server_message(S::Welcome(w)))
            }
            _ => m,
        };
        client.on_server_message(&m, 0.0);
    }
    let id = client.rider_id().unwrap();
    assert_eq!(
        server.session().roundabout_exit(id),
        Some(RingExit::Straight)
    );
    let h = Harness {
        server,
        conn,
        client,
        notices: Vec::new(),
        time_s: 0.0,
    };
    let [server, client] = ride_on(h, 160.0, |c, d| {
        if d > 5.0 {
            c.set_roundabout_exit(RingExit::MainRoad);
        }
        assert_eq!(c.roundabout_message(), None, "nothing to an older server");
    });
    assert_eq!(server, BY_CHOICE[0].1);
    assert_eq!(client, server, "the prediction");
}

/// The arrows show the exit the setting leads to, a chosen exit wins.
#[test]
fn the_arrows_show_the_choice_and_a_key_wins() {
    let mut chosen = false;
    let [server, client] = ride_choosing(
        five_arms(400.0),
        FROM_SOUTH,
        160.0,
        RingExit::First,
        |c, d| {
            if d > 1.0
                && c.next_junction()
                    .is_some_and(|(j, _)| j.vertex == VertexId(0))
            {
                let (j, _) = c.next_junction().unwrap();
                assert_eq!(j.exits[j.default].edge, 0);
                if let Some(v) = c.junction_view().filter(|_| !chosen) {
                    let name = &v.exits[v.selected].name;
                    assert_eq!(name, "Arm 0", "the arrow: the first exit");
                    chosen = true;
                }
                let stay = j.exits.iter().find(|e| e.edge == 5).unwrap();
                c.free.as_mut().unwrap().choice = Some(TurnChoice {
                    junction: j.vertex,
                    edge: stay.edge,
                    forward: stay.forward,
                });
            }
        },
    );
    assert!(chosen, "the arrows were shown");
    // Past the first exit by choice: the next one is the first now.
    assert_eq!(server, [4, 9, 5, 1]);
    assert_eq!(client, server);
}
