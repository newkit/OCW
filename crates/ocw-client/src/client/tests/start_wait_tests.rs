//! The ride begins when the rider sees it (spec 3.2.8 stage 10; found on
//! the test server's ride page: at the first picture the clock stood at
//! 0:00:12 and the rider rolled at 23 km/h), through the client and the
//! in-memory server.

use super::*;

/// The app's own server: rider and bots wait without a limit.
fn alone(bots: u32) -> GameServer {
    GameServer::new(route(), local_config_fixed(bots, 7))
}

/// A server for riders together.
fn together() -> GameServer {
    GameServer::new(
        route(),
        ServerConfig {
            real_epoch_ms: Some(1_795_000_000_000),
            weather_seed: Some(7),
            ..Default::default()
        },
    )
}

fn waiting() -> ClientCore {
    let mut c = ClientCore::new(route(), "Bea Climber", RiderProfile::default());
    c.wait_at_start();
    c
}

fn server_state(h: &Harness) -> ocw_sim::RiderState {
    let id = h.client.rider_id().unwrap();
    h.server.session().rider_state(id).unwrap()
}

/// What the apps do in the first frame without the loading picture.
fn seen(h: &mut Harness) {
    assert!(h.client.begin_ride(h.time_s));
    let bytes = h.client.ready_message().expect("the server is told");
    h.send(&bytes);
    assert_eq!(h.client.ready_message(), None, "once");
}

fn record(rec: &mut crate::recording::RideRecorder, h: &Harness) {
    crate::recording::observe_client(rec, &h.client, h.time_s, 1_795_000_000);
}

/// However long the loading takes and however hard the rider pedals: at
/// the first picture the rider stands at the start point, clock, distance
/// and recording at zero; from there on the ride runs as ever.
#[test]
fn a_ride_alone_begins_with_its_first_picture() {
    let mut h = Harness::with(alone(2), waiting());
    let mut rec = crate::recording::RideRecorder::new("Test");
    let start = server_state(&h).distance;
    let bots: Vec<f64> = (h.server.session().snapshot().iter())
        .map(|r| r.state.distance)
        .collect();
    for _ in 0..200 {
        h.ride(300.0, 1.0);
        record(&mut rec, &h);
    }
    let s = server_state(&h);
    assert_eq!((s.distance, s.speed), (start, 0.0));
    assert_eq!(h.client.state().distance, start);
    assert_eq!(h.client.state().speed, 0.0);
    assert_eq!(h.client.ride_time_s(h.time_s, h.time_s), 0.0);
    assert!(
        rec.records().is_empty(),
        "nothing recorded behind the picture"
    );
    let now: Vec<f64> = (h.server.session().snapshot().iter())
        .map(|r| r.state.distance)
        .collect();
    assert_eq!(now, bots, "the bots wait too");

    seen(&mut h);
    let t0 = h.time_s;
    assert_eq!(h.client.ride_time_s(t0, t0), 0.0);
    h.ride(300.0, 10.0);
    record(&mut rec, &h);
    assert!((h.client.ride_time_s(h.time_s, h.time_s) - 10.0).abs() < 0.05);
    assert_eq!(rec.records().len(), 1);
    let (own, truth) = (h.client.state().distance, server_state(&h).distance);
    assert!(truth > start + 20.0, "{truth}");
    assert!((own - truth).abs() < 1.0, "{own} / {truth}");
}

/// With others the server holds only the joining rider, and lets an app
/// that never shows its ride go after two minutes.
#[test]
fn a_joining_rider_is_held_but_not_for_ever() {
    let mut h = Harness::with(together(), waiting());
    let start = server_state(&h).distance;
    h.ride(250.0, ocw_server::START_HOLD_S - 1.0);
    assert_eq!(server_state(&h).distance, start);
    h.ride(250.0, 11.0);
    assert!(server_state(&h).distance > start + 10.0);
}

/// A slow line: an app that says it still loads is held on, but not for
/// ever; its first picture lets the rider go.
#[test]
fn a_slow_first_join_is_held_while_it_loads() {
    let mut h = Harness::with(together(), waiting());
    let start = server_state(&h).distance;
    let load = |h: &mut Harness, s: u32| {
        let mut said = 0;
        for _ in 0..s {
            h.ride(250.0, 1.0);
            if let Some(m) = h.client.still_loading_message(h.time_s) {
                h.send(&m);
                said += 1;
            }
        }
        said
    };
    let said = load(&mut h, 400);
    assert!((18..=21).contains(&said), "{said} messages");
    assert_eq!(server_state(&h).distance, start, "six minutes and more");
    assert_eq!(h.client.state().distance, start);
    load(&mut h, ocw_server::START_HOLD_MOST_S as u32 - 380);
    assert!(server_state(&h).distance > start + 10.0, "not for ever");

    let mut h = Harness::with(together(), waiting());
    load(&mut h, 200);
    seen(&mut h);
    assert_eq!(h.client.still_loading_message(h.time_s + 60.0), None);
    h.ride(250.0, 5.0);
    assert!(server_state(&h).distance > start + 5.0);
    // Late news of the load never holds a rider who rides.
    h.send(&crate::client::still_loading());
    h.ride(250.0, 1.0);
    assert!(h.client.state().speed > 1.0);
}

/// A rider who comes back into the session goes on riding: not held again.
#[test]
fn a_rider_who_rejoins_is_not_held() {
    let mut h = Harness::with(together(), waiting());
    seen(&mut h);
    h.ride(250.0, 10.0);
    let (id, at) = (h.client.rider_id().unwrap(), server_state(&h).distance);
    // (The app shows its loading picture again.)
    h.client.wait_at_start();
    h.conn = h.server.connect();
    let hello = h.client.hello();
    h.send(&hello);
    assert_eq!(h.client.rider_id(), Some(id), "the same rider");
    assert!(!h.server.session().start_held(id));
    h.ride(250.0, 5.0);
    assert!(server_state(&h).distance > at + 5.0);
}

/// An older server does not know the wait: the rider rolls there as
/// before, and nothing is sent it would not know; the ride's clock still
/// begins with the picture.
#[test]
fn an_older_server_is_left_alone() {
    let mut client = ClientCore::new(route(), "Bea Climber", RiderProfile::default());
    let mut server = together();
    let conn = server.connect();
    // (Its hello without the wish is the older server's ignoring it.)
    let old = client.hello();
    client.wait_at_start();
    let mut h = Harness {
        server,
        conn,
        client,
        notices: Vec::new(),
        time_s: 0.0,
    };
    h.send(&old);
    h.ride(250.0, 10.0);
    let truth = server_state(&h).distance;
    assert!(truth > 20.0);
    assert!((h.client.state().distance - truth).abs() < 1.0);
    assert!(h.client.begin_ride(h.time_s));
    assert_eq!(h.client.ready_message(), None);
    assert_eq!(h.client.still_loading_message(h.time_s), None);
    assert_eq!(h.client.ride_time_s(h.time_s + 3.0, 99.0), 3.0);
}

/// An older app asks for nothing and is not held; without a loading
/// picture the ride time is the session's, as before.
#[test]
fn a_client_without_a_picture_rides_at_once() {
    let client = ClientCore::new(route(), "Bea Climber", RiderProfile::default());
    let mut h = Harness::with(together(), client);
    h.ride(250.0, 5.0);
    assert!(server_state(&h).distance > 5.0);
    assert!(!h.client.waits_at_start());
    assert_eq!(h.client.ride_time_s(5.0, 42.0), 42.0);
    assert!(!h.client.begin_ride(5.0));
}

/// A planned ride keeps its start time: its clock runs while a rider's app
/// still loads, and that rider follows as soon as they see it.
#[test]
fn a_planned_start_does_not_wait() {
    const T0_MS: i64 = 1_800_000_000_000;
    let mut server = GameServer::new(
        route(),
        ServerConfig {
            real_epoch_ms: Some(T0_MS),
            ..Default::default()
        },
    );
    server.set_scheduled_event(Some(ocw_server::scheduled::ScheduledEvent {
        start_unix_s: T0_MS / 1000 + 30,
        start: ocw_protocol::event_start(
            &ocw_sim::EventSpec::Race {
                laps: None,
                length_m: Some(400.0),
            },
            Some(0),
        ),
        pen_s: 20,
        announcer_seed: 1,
    }));
    let mut h = Harness::with(server, waiting());
    // A second rider who sees everything.
    let conn = h.server.connect();
    let mut ada = ClientCore::new(route(), "Ada Rider", RiderProfile::default());
    for r in h.server.handle(conn, &ada.hello()) {
        ada.on_server_message(&r, 0.0);
    }
    let ada_id = ada.rider_id().unwrap();
    let sample = ada.on_device_event(power(250.0, 0.0)).unwrap();
    h.server.handle(conn, &sample);
    for i in 1..=40 {
        h.server.poll_scheduled_event(T0_MS + i * 1000);
        h.ride(250.0, 1.0);
    }
    let late = server_state(&h).distance;
    let first = h.server.session().rider_state(ada_id).unwrap().distance;
    assert!(
        first > late + 20.0,
        "the ride began on time: {first} / {late}"
    );
    seen(&mut h);
    h.ride(250.0, 10.0);
    assert!(server_state(&h).distance > late + 20.0);
}
