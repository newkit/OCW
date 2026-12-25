//! A free ride with no input leaves a roundabout (spec 2.2.1 rule 0; the
//! bug of 2026-12-25: a rider who pressed nothing at the starts "Vaduz"
//! and "Andorra la Vella", which lie on a ring, circled there for ever),
//! through the client and the in-memory server.

use super::*;
use ocw_sim::FreeRideStart;
use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};

/// The ring's radius (m) and the way round it.
const R: f64 = 11.0;
const LAP_M: f64 = 2.0 * std::f64::consts::PI * R;

/// A roundabout ridden counter-clockwise round (0, 0) of four one-way
/// arcs named "Ring" (edges 4 – 7, arc k from arm k on) with four arms of
/// 400 m (edges 0 – 3: east, north, west, south; west and east secondary).
fn roundabout() -> Arc<RoadNetwork> {
    let at = |r: f64, deg: f64| [r * deg.to_radians().cos(), -r * deg.to_radians().sin()];
    let mut vertices: Vec<[f64; 2]> = (0..4).map(|k| at(R, 90.0 * f64::from(k))).collect();
    vertices.extend((0..4).map(|k| at(R + 400.0, 90.0 * f64::from(k))));
    let edge = |i: u32, from: u32, to: u32, points: Vec<[f64; 2]>| Edge {
        id: EdgeId(500 + u64::from(i)),
        from: VertexId(from),
        to: VertexId(to),
        points,
        class: match i {
            0 | 2 => RoadClass::Secondary,
            1 | 3 => RoadClass::Residential,
            _ => RoadClass::Primary,
        },
        name: Some(if i < 4 {
            format!("Arm {i}")
        } else {
            "Ring".into()
        }),
        width_m: if i < 4 { 6.0 } else { 8.0 },
        bridge: false,
        tunnel: false,
        dead_end_m: None,
        boundary: false,
        oneway: if i < 4 { Oneway::No } else { Oneway::Forward },
        bike: Default::default(),
        osm_way: i64::from(i),
        profile: Vec::new(),
    };
    let mut edges: Vec<Edge> = (0..4)
        .map(|k| {
            let ends = vec![vertices[k as usize], vertices[k as usize + 4]];
            edge(k, k, k + 4, ends)
        })
        .collect();
    for k in 0..4 {
        let to = (k + 1) % 4;
        let mut points: Vec<[f64; 2]> = (0..=9)
            .map(|i| at(R, 90.0 * f64::from(k) + 10.0 * f64::from(i)))
            .collect();
        points[9] = vertices[to as usize];
        edges.push(edge(4 + k, k, to, points));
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
    let net = roundabout();
    let server = GameServer::new(
        ocw_server::Course::FreeRide {
            net: net.clone(),
            start,
        },
        ServerConfig {
            bots: 0,
            start_m: 0.0,
            voice: None,
            ..Default::default()
        },
    );
    let mut h = Harness::with(
        server,
        ClientCore::free_ride(net, "Ada Rider", RiderProfile::default()),
    );
    let mut ridden = [Vec::new(), Vec::new()];
    let own = loop {
        h.ride(200.0, 0.02);
        if let Some(id) = h.client.rider_id() {
            break id;
        }
    };
    for _ in 0..(120 * 50) {
        h.ride(200.0, 0.02);
        // What the apps' glue sends each frame: nothing was pressed, so
        // no choice goes out.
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
            let (edge, ..) = at.expect("on a road");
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
