//! Whole rides (spec 11.4.3 T7): a route ridden from its start to its
//! finish – the end in the HUD, the FIT file the recorder writes (valid,
//! read back: records, distance, time and total ascent match the ride),
//! the training history's entry – and a race of two clients on one server
//! from the countdown to the results, the same on both.

use super::*;
use crate::history::{History, RideContext, RideEntry};
use crate::recording::{RideRecorder, observe_client};
use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};

/// Wall clock of the rides' start (2025-11-14 10:00 UTC).
const START_UNIX: i64 = 1_763_114_400;

/// Three 400 m edges east along z = 0 with a road profile: 100 → 120 m,
/// 120 → 140 m, 140 → 130 m (40 m up, 10 m down).
fn hill_road() -> Arc<RoadNetwork> {
    let heights = [(100.0, 120.0), (120.0, 140.0), (140.0, 130.0)];
    let vertices: Vec<[f64; 2]> = (0..=3).map(|i| [f64::from(i) * 400.0, 0.0]).collect();
    let edges = heights
        .iter()
        .enumerate()
        .map(|(i, &(a, b))| {
            let n = (400.0 / ocw_world::graph::PROFILE_STEP_M) as usize;
            Edge {
                id: EdgeId(800 + i as u64),
                from: VertexId(i as u32),
                to: VertexId(i as u32 + 1),
                points: vec![vertices[i], vertices[i + 1]],
                class: RoadClass::Tertiary,
                name: Some("Ada's Hill Road".into()),
                width_m: 6.0,
                bridge: false,
                tunnel: false,
                dead_end_m: None,
                boundary: false,
                oneway: Oneway::No,
                bike: Default::default(),
                osm_way: i as i64,
                profile: (0..=n).map(|k| a + (b - a) * k as f64 / n as f64).collect(),
            }
        })
        .collect();
    Arc::new(
        RoadNetwork::new(RoadGraph {
            vertices,
            edges,
            boundary_vertices: Default::default(),
        })
        .with_package_name("Hill test"),
    )
}

/// The route over the whole road (not a loop).
fn hill_route(net: &RoadNetwork) -> Arc<RoutePlan> {
    let steps = (0..3)
        .map(|e| ocw_world::Segment::whole(net, e, true))
        .collect();
    Arc::new(RoutePlan::new(net, "Ada's Hill", steps, false).unwrap())
}

impl Harness {
    /// A route ride over [`hill_road`] from its start, on real-world
    /// coordinates (the GPS track).
    fn hill_ride() -> Self {
        let net = hill_road();
        let plan = hill_route(&net);
        let server = GameServer::new(
            ocw_server::Course::RouteRide {
                net: net.clone(),
                plan: plan.clone(),
            },
            ServerConfig {
                bots: 0,
                start_m: 0.0,
                voice: None,
                ..Default::default()
            },
        );
        Self::with(
            server,
            ClientCore::free_ride(net, "Ada Rider", RiderProfile::default())
                .with_geo_origin((47.14, 9.52))
                .with_route_plan(plan),
        )
    }

    /// Rides `seconds` with the recorder sampling every tick, as the apps'
    /// recording systems do.
    fn ride_recorded(&mut self, rec: &mut RideRecorder, watts: f64, seconds: f64) {
        let steps = (seconds / 0.1).round() as u32;
        for _ in 0..steps {
            self.ride(watts, 0.1);
            observe_client(
                rec,
                &self.client,
                self.time_s,
                START_UNIX + self.time_s as i64,
            );
        }
    }
}

/// A route ridden to its finish (T7): the HUD says it is finished and
/// warns of nothing, the FIT file is valid and its totals are the ride's,
/// and the history entry has them too.
#[test]
fn a_route_ridden_to_its_finish_ends_with_its_fit_file_and_history_entry() {
    let mut h = Harness::hill_ride();
    let mut rec = RideRecorder::new(h.client.course_name());
    let mut finished_at = None;
    for _ in 0..600 {
        h.ride_recorded(&mut rec, 300.0, 1.0);
        if h.client
            .route_status()
            .is_some_and(|s| s.contains("(finished)"))
        {
            finished_at = Some(h.time_s);
            break;
        }
    }
    let finished_at = finished_at.expect("the route is finished within 10 minutes");
    let own = h.client.rider_id().unwrap();
    let d = h.client.state().distance;
    // The route's whole length ridden (1200 m less the start's and the
    // end's trims of the path).
    let own_path = h.client.free.as_ref().unwrap().own.clone().unwrap();
    let p = own_path.route_progress(d).expect("on a route");
    assert!(p.finished && p.length_m > 1180.0, "{p:?}");
    // Finished in the end's turn (the road ends there), within 10 m of it.
    assert!(d >= p.length_m - 10.0, "at {d:.1} m of {}", p.length_m);
    // The end in the HUD: the route's name with "(finished)", no
    // "off the route" warning.
    let mut view = ocw_render::RideView::new(Route::test_loop());
    crate::view::fill(
        &mut view,
        &h.client,
        h.time_s,
        h.time_s,
        0.0,
        crate::view::Notices::default(),
        false,
    );
    assert_eq!(view.route_status.as_deref(), Some("Ada's Hill (finished)"));
    // No warning that the rider left the route (the road ends here: the
    // free ride after the route turns, "U-turn").
    let notice = h.client.notice().unwrap_or_default();
    assert!(!notice.contains("off the route"), "{notice}");
    assert!(h.client.prediction_error().abs() < 0.5);
    let server_d = h.server.session().rider_state(own).unwrap().distance;
    assert!((server_d - d).abs() < 1.0, "server {server_d} vs {d}");
    // The ride ends: the FIT file.
    let ridden = rec.distance_m();
    let ride = rec.finish().expect("a ride");
    assert_eq!(ride.meta.route, "Ada's Hill");
    let bytes = ocw_fit::encode(&ride.activity);
    let back = ocw_fit::decode(&bytes).expect("a valid FIT file (header, CRC)");
    assert_eq!(back.records.len(), ride.activity.records.len());
    assert_eq!(back.start_unix_s, START_UNIX);
    let s = ocw_fit::Summary::of(&back.records);
    // Distance and time within 1 % of the ride.
    assert!(
        (s.distance_m - ridden).abs() <= ridden * 0.01,
        "{} vs {ridden}",
        s.distance_m
    );
    assert!(
        (s.distance_m - d).abs() <= d * 0.01,
        "FIT {} m vs ridden to {d:.0} m",
        s.distance_m
    );
    assert!(
        (s.elapsed_s - finished_at).abs() <= finished_at * 0.01 + 1.0,
        "{} s vs {finished_at} s",
        s.elapsed_s
    );
    // Total ascent and descent: the road's 40 m up and 10 m down (the
    // recorded altitude is the road's at each second).
    assert!((s.ascent_m - 40.0).abs() < 2.0, "ascent {}", s.ascent_m);
    assert!(s.descent_m < 12.0, "descent {}", s.descent_m);
    assert!(s.avg_power_w.is_some_and(|p| (p - 300.0).abs() < 1.0));
    // The GPS track is on the world's coordinates.
    let p = back
        .records
        .last()
        .unwrap()
        .position
        .expect("a GPS position");
    assert!(
        (p.0 - 47.14).abs() < 0.01 && (p.1 - 9.52).abs() < 0.03,
        "{p:?}"
    );
    // The history entry, through its stored text.
    let entry = RideEntry::from_activity(
        &back,
        RideContext {
            id: crate::recording::file_stem(START_UNIX),
            world: "Hill test".into(),
            route: ride.meta.route.clone(),
            fit: Some(format!("{}.fit", crate::recording::file_stem(START_UNIX))),
            ..RideContext::default()
        },
    );
    let mut history = History::new("Ada Rider");
    history.add(entry);
    let again = History::parse(&history.to_json()).expect("the history's text");
    let e = again.nth_newest(0).expect("the ride");
    assert_eq!(e.id, "2025-11-14_10-00-00");
    assert_eq!(e.route, "Ada's Hill");
    assert!((e.distance_m - s.distance_m).abs() < 0.1);
    assert!((e.ascent_m - s.ascent_m).abs() < 0.1);
    assert!(e.avg_power_w.is_some() && !e.track.is_empty());
    assert!(!e.climbs.is_empty(), "the 40 m climb is a climb");
}

/// A route file that ends (not a graph route): the rider stops at its
/// end (spec 5.2 *End of a route*) and the FIT file ends there too.
#[test]
fn a_route_file_ridden_to_its_end_stops_there_and_the_fit_file_ends_there() {
    let points: Vec<[f64; 3]> = (0..=60)
        .map(|i| {
            let x = f64::from(i) * 10.0;
            // 0 → 24 m over the first 400 m, then flat.
            [x, (x * 0.06).min(24.0), 0.0]
        })
        .collect();
    let route = Route::from_points("bea-hill", "Bea's Hill", points, false, 6.0).unwrap();
    let length = route.length();
    let server = GameServer::new(
        route.clone(),
        ServerConfig {
            bots: 0,
            start_m: 0.0,
            voice: None,
            ..Default::default()
        },
    );
    let mut h = Harness::with(
        server,
        ClientCore::new(route, "Bea Climber", RiderProfile::default()),
    );
    let mut rec = RideRecorder::new(h.client.course_name());
    h.ride_recorded(&mut rec, 280.0, 240.0);
    let own = h.client.rider_id().unwrap();
    let st = h.server.session().rider_state(own).unwrap();
    assert!(
        (st.distance - length).abs() < 1e-6,
        "{} of {length}",
        st.distance
    );
    assert_eq!(st.speed, 0.0, "stopped at the end");
    assert!((h.client.state().distance - length).abs() < 0.5);
    let ride = rec.finish().unwrap();
    let back = ocw_fit::decode(&ocw_fit::encode(&ride.activity)).unwrap();
    let s = ocw_fit::Summary::of(&back.records);
    assert!(
        (s.distance_m - length).abs() <= length * 0.01,
        "{} vs {length}",
        s.distance_m
    );
    assert!((s.ascent_m - 24.0).abs() < 1.5, "ascent {}", s.ascent_m);
    // Standing at the end: the last records do not add distance.
    let last = &back.records[back.records.len() - 5..];
    assert!(
        last.iter()
            .all(|r| (r.distance_m - s.distance_m).abs() < 0.5)
    );
}

/// A server with two clients, stepped tick by tick.
struct Two {
    server: GameServer,
    conns: [ocw_server::ConnectionId; 2],
    clients: [ClientCore; 2],
    t: f64,
}

impl Two {
    fn new(route: Route) -> Self {
        let mut server = GameServer::new(
            route.clone(),
            ServerConfig {
                bots: 0,
                start_m: 0.0,
                allow_local_events: true,
                voice: None,
                ..Default::default()
            },
        );
        let mut clients = [
            ClientCore::new(route.clone(), "Ada Rider", RiderProfile::default()),
            ClientCore::new(route, "Bea Climber", RiderProfile::default()),
        ];
        let mut conns = Vec::new();
        for c in &mut clients {
            let conn = server.connect();
            for reply in server.handle(conn, &c.hello()) {
                c.on_server_message(&reply, 0.0);
            }
            conns.push(conn);
        }
        Self {
            server,
            conns: [conns[0], conns[1]],
            clients,
            t: 0.0,
        }
    }

    fn send(&mut self, from: usize, bytes: &[u8]) {
        for reply in self.server.handle(self.conns[from], bytes) {
            self.clients[from].on_server_message(&reply, self.t);
        }
    }

    /// `seconds` at 50 Hz, the clients pedalling `watts` (4 Hz samples).
    fn ride(&mut self, watts: [f64; 2], seconds: f64) {
        let ticks = (seconds * f64::from(ocw_core::SIM_TICK_HZ)).round() as u32;
        for _ in 0..ticks {
            if (self.t * 4.0).fract() < 1e-9 {
                for (i, &w) in watts.iter().enumerate() {
                    if let Some(s) = self.clients[i].on_device_event(power(w, self.t)) {
                        self.send(i, &s);
                    }
                }
            }
            let out = self.server.tick();
            let directed = self.server.take_directed();
            for i in 0..2 {
                let mine = directed
                    .iter()
                    .filter(|(to, _)| *to == self.conns[i])
                    .map(|(_, m)| m);
                for b in out.iter().chain(mine) {
                    self.clients[i].on_server_message(b, self.t);
                }
                self.clients[i].predict_step();
            }
            self.t += ocw_core::SIM_DT;
            self.t = (self.t * 1000.0).round() / 1000.0;
        }
    }

    fn view(&self, i: usize) -> ocw_render::EventView {
        self.clients[i].event_view(self.t).expect("an event")
    }
}

/// An event with two clients (T7): Ada starts a 400 m race, both see the
/// countdown, then their places (Ada ahead at 320 W, Bea at 180 W), and at
/// the finish the same results on both screens – Ada first.
#[test]
fn a_race_of_two_clients_from_the_countdown_to_the_same_results() {
    let mut two = Two::new(Route::test_loop());
    two.ride([200.0, 200.0], 2.0);
    let race = ocw_sim::EventSpec::Race {
        laps: None,
        length_m: Some(400.0),
    };
    two.send(0, &ClientCore::event_start_message(&race, Some(0)));
    two.ride([200.0, 200.0], 2.0);
    let ids = [
        two.clients[0].rider_id().unwrap(),
        two.clients[1].rider_id().unwrap(),
    ];
    // The countdown on both.
    for i in 0..2 {
        let v = two.view(i);
        assert_eq!(v.title, "Race - 0.4 km", "{i}: {v:?}");
        assert!(v.countdown.is_some(), "{i}: the countdown: {v:?}");
    }
    two.ride([320.0, 180.0], 20.0);
    // Racing: Ada leads, both see it.
    let lines: Vec<String> = (0..2).map(|i| two.view(i).lines[0].clone()).collect();
    assert!(lines[0].starts_with("P1/2"), "{lines:?}");
    assert!(lines[1].starts_with("P2/2"), "{lines:?}");
    // To the finish: the results on both, the same order.
    let mut done = false;
    for _ in 0..240 {
        two.ride([320.0, 180.0], 0.5);
        if (0..2).all(|i| two.clients[i].results_showing(two.t)) {
            done = true;
            break;
        }
    }
    assert!(done, "both finished and see the results");
    let rows: Vec<Vec<(u32, String)>> = (0..2)
        .map(|i| {
            two.view(i)
                .results
                .expect("the results panel")
                .rows
                .iter()
                .map(|r| (r.rider, r.name.clone()))
                .collect()
        })
        .collect();
    assert_eq!(rows[0], rows[1], "the same results on both screens");
    assert_eq!(rows[0].len(), 2);
    assert_eq!(rows[0][0].0, ids[0].0, "Ada first: {rows:?}");
    assert_eq!(rows[0][1].0, ids[1].0);
    for i in 0..2 {
        let v = two.view(i);
        let local: Vec<bool> = v.results.unwrap().rows.iter().map(|r| r.is_local).collect();
        assert_eq!(local, if i == 0 { [true, false] } else { [false, true] });
        assert!(v.lines[0].starts_with("Finished P"), "{i}: {:?}", v.lines);
    }
}

/// A straight road through `lls` (lat, lon), built into the metres of
/// `proj` as `world-builder` builds a package's roads (spec 4.7.3 KP), at
/// 115 m.
fn road_on_the_globe(proj: &ocw_world::geo::Projection, lls: &[(f64, f64)]) -> Arc<RoadNetwork> {
    let vertices: Vec<[f64; 2]> = lls
        .iter()
        .map(|&(lat, lon)| proj.project(lat, lon))
        .collect();
    let edges = (0..lls.len() - 1)
        .map(|i| {
            let (a, b) = (vertices[i], vertices[i + 1]);
            let n = ((b[0] - a[0]).hypot(b[1] - a[1]) / ocw_world::graph::PROFILE_STEP_M).ceil()
                as usize;
            Edge {
                id: EdgeId(900 + i as u64),
                from: VertexId(i as u32),
                to: VertexId(i as u32 + 1),
                points: vec![a, b],
                class: RoadClass::Tertiary,
                name: Some("Ada-Allee".into()),
                width_m: 6.0,
                bridge: false,
                tunnel: false,
                dead_end_m: None,
                boundary: false,
                oneway: Oneway::No,
                bike: Default::default(),
                osm_way: 1,
                profile: vec![115.0; n + 1],
            }
        })
        .collect();
    Arc::new(
        RoadNetwork::new(RoadGraph {
            vertices,
            edges,
            boundary_vertices: Default::default(),
        })
        .with_package_name("UTM test"),
    )
}

/// Spec 4.7.3 KP (UTM, 4.7.4 Q1 (a)): a ride in a world built in UTM, in
/// memory – a 2.2 km east–west road in Karlsruhe, where the Black Forest
/// set's local rule made such roads 1.9 % long. The route's length in the
/// world is its length on the map (the WGS84 ellipsoid) within 0.1 %, and
/// so is the FIT file's distance against its own GPS track.
#[test]
fn a_ride_in_a_utm_world_records_the_distance_of_the_map() {
    use ocw_world::geo::{Projection, ellipsoid_distance_m};
    let proj = Projection::utm_around(49.01, 8.42);
    let lls: Vec<(f64, f64)> = (0..=3)
        .map(|i| (49.0094, 8.40 + 0.0103 * f64::from(i)))
        .collect();
    let net = road_on_the_globe(&proj, &lls);
    let steps = (0..3)
        .map(|e| ocw_world::Segment::whole(&net, e, true))
        .collect();
    let plan = Arc::new(RoutePlan::new(&net, "Ada-Allee", steps, false).unwrap());
    // The route against the map: < 0.1 % (UTM 32N's scale is 0.9996 here).
    let route_map: f64 = lls
        .windows(2)
        .map(|w| ellipsoid_distance_m(w[0], w[1]))
        .sum();
    let err = (plan.length_m() - route_map) / route_map;
    assert!(
        err.abs() < 1e-3,
        "route {} m vs map {route_map} m",
        plan.length_m()
    );
    let server = GameServer::new(
        ocw_server::Course::RouteRide {
            net: net.clone(),
            plan: plan.clone(),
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
        ClientCore::free_ride(net, "Ada Rider", RiderProfile::default())
            .with_projection(proj)
            .with_route_plan(plan),
    );
    assert_eq!(h.client.geo_projection(), Some(proj));
    let mut rec = RideRecorder::new(h.client.course_name());
    for _ in 0..900 {
        h.ride_recorded(&mut rec, 300.0, 1.0);
        if h.client
            .route_status()
            .is_some_and(|s| s.contains("(finished)"))
        {
            break;
        }
    }
    let ride = rec.finish().expect("a ride");
    let back = ocw_fit::decode(&ocw_fit::encode(&ride.activity)).expect("a valid FIT file");
    let (first, last) = (back.records.first().unwrap(), back.records.last().unwrap());
    let fit_m = last.distance_m - first.distance_m;
    assert!(fit_m > 2000.0, "ridden {fit_m} m");
    let track: Vec<(f64, f64)> = back.records.iter().filter_map(|r| r.position).collect();
    assert_eq!(
        track.len(),
        back.records.len(),
        "every record has a position"
    );
    let map_m: f64 = track
        .windows(2)
        .map(|w| ellipsoid_distance_m(w[0], w[1]))
        .sum();
    let err = (fit_m - map_m) / map_m;
    assert!(
        err.abs() < 1e-3,
        "FIT {fit_m:.1} m vs map {map_m:.1} m ({err:+.5})"
    );
    // The GPS track lies on the road on the globe: every position within
    // a few metres (the lane) of the road's parallel at 49.0094 N.
    for &(lat, lon) in &track {
        let off = (lat - 49.0094).to_radians() * 6_371_000.0;
        assert!(off.abs() < 6.0, "{lat} {lon}: {off} m");
        assert!((8.39..=8.44).contains(&lon), "{lon}");
    }
}
