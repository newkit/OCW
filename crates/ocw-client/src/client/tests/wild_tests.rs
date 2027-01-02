//! Route-free steering across the real client/server message boundary.

use super::*;
use ocw_protocol::decode_client;

fn wild(h: &mut Harness, on: bool) {
    h.client.set_wild(on);
    let bytes = h.client.steer_message(h.time_s).expect("mode transition");
    assert!(matches!(decode_client(&bytes), Ok(C::Steer(s)) if s.wild == on));
    h.send(&bytes);
}

fn no_guidance(client: &mut ClientCore) {
    assert!(client.guidance_suspended());
    assert_eq!(client.course_name(), "Wild mode");
    assert!(client.route_plan().is_none());
    assert!(client.route_edges().is_empty());
    assert_eq!(client.route_lap(), None);
    assert_eq!(client.route_to_go_m(), None);
    assert_eq!(client.on_route(), None);
    assert_eq!(client.route_status(), None);
    assert!(client.junction_view().is_none() && !client.junction_active());
    assert!(client.turn(1).is_none());
    assert!(client.choose_exit(0).is_none());
    assert!(client.choose_direction("right").is_none());
    assert!(client.turn_message().is_none());
    assert!(client.roundabout_message().is_none());
    assert!(client.u_turn(60.0).is_none());
    assert!(client.rejoin_route().is_err());
}

#[test]
fn wild_drops_turns_and_follows_the_road_past_a_planned_turn() {
    let mut h = Harness::route_ride(0);
    h.ride(250.0, 7.0);
    let id = h.client.rider_id().unwrap();
    let plan = h.client.route_plan().unwrap().clone();
    // At vertex 2 the course turns south. Queue a different exit and
    // roundabout choice just before switching modes.
    h.client.choose_direction("straight").unwrap();
    let old = h.client.turn_message().unwrap();
    h.send(&old);
    assert!(h.client.sync.turn_copy.is_some());
    h.client.set_roundabout_exit(RingExit::First);
    let paths = h.client.stats().path_updates;
    wild(&mut h, true);
    h.send(&old);
    h.client.set_roundabout_exit(RingExit::Random);
    no_guidance(&mut h.client);
    assert!(h.client.sync.turn_copy.is_none() && h.client.sync.sent_turns.is_empty());
    let mut sample = v1::SensorSample::default();
    h.client.sample_extras(&mut sample);
    assert!(sample.turn.is_none());
    assert!(sample.steer.unwrap().wild);
    assert!(h.server.session().path(id).unwrap().plan().is_none());
    assert!(
        h.server.session().plan().is_some(),
        "other riders keep the course"
    );
    h.ride(250.0, 40.0);
    no_guidance(&mut h.client);
    let (a, b) = h.positions();
    assert!(
        b.direction[0] > 0.99 && b.position[0] > 600.0,
        "east, past the turn: {b:?}"
    );
    assert!(close(a.position, b.position, 1.0), "{a:?} {b:?}");
    assert_eq!(h.client.stats().path_updates, paths);
    let before = h.client.state();
    wild(&mut h, false);
    assert_eq!(h.client.state(), before);
    h.ride(250.0, 0.3);
    assert!(h.client.stats().path_updates > paths);
    assert_eq!(h.client.route_plan(), Some(&plan));
    assert_eq!(h.client.on_route(), Some(false));
    assert!(h.client.notice().unwrap().contains("Off the route"));
}

#[test]
fn wild_hides_fixed_and_graph_routes_and_survives_the_menu() {
    for mut h in [
        Harness::new(0, true),
        Harness::route_ride(0),
        Harness::free(0),
    ] {
        h.ride(200.0, 1.0);
        let id = h.client.rider_id().unwrap();
        let was = h.client.course_name().to_owned();
        let mut view = ocw_render::RideView::new(h.client.route().clone());
        wild(&mut h, true);
        h.client.hold_steering();
        no_guidance(&mut h.client);
        assert!(h.server.session().wild(id));
        h.client.release_steering();
        no_guidance(&mut h.client);
        crate::view::fill(
            &mut view,
            &h.client,
            h.time_s,
            1.0,
            0.0,
            Default::default(),
            false,
        );
        assert!(view.wild && view.route_to_go_m.is_none() && view.route_lap.is_none());
        assert!(view.junction.is_none() && view.route_status.is_none());
        assert!(view.local().is_some(), "rider is still drawn");
        wild(&mut h, false);
        h.ride(200.0, 0.5);
        assert_eq!(h.client.course_name(), was);
        assert!(!h.server.session().wild(id));
        crate::view::fill(
            &mut view,
            &h.client,
            h.time_s,
            1.5,
            0.0,
            Default::default(),
            false,
        );
        assert!(!view.wild);
    }
}

#[test]
fn wild_resume_does_not_apply_old_progress_to_a_later_restart() {
    let mut h = Harness::route_ride(0);
    h.ride(250.0, 46.0);
    let start = h.client.route_to_go_m().unwrap();
    assert!(start < 900.0);
    wild(&mut h, true);
    h.ride(250.0, 0.5);
    wild(&mut h, false);
    h.ride(250.0, 0.5);
    assert!(h.client.route_to_go_m().unwrap() < start);
    h.send(&h.client.restart_message().unwrap());
    h.ride(0.0, 0.5);
    assert_eq!(h.client.on_route(), Some(true));
    assert!(h.client.route_to_go_m().unwrap() > 1190.0);
}

#[test]
fn wild_reconnects_without_a_course_and_a_restart_restores_it() {
    for mut h in [Harness::new(0, true), Harness::route_ride(0)] {
        h.ride(250.0, 5.0);
        let id = h.client.rider_id().unwrap();
        let name = h.client.course_name().to_owned();
        wild(&mut h, true);
        h.ride(250.0, 45.0);
        let paths = h.client.stats().path_updates;
        h.client.set_roundabout_exit(RingExit::First);
        h.client.set_start_at(Some((47.1, 9.5)));
        let hello = h.client.hello();
        let Ok(C::Hello(wire)) = decode_client(&hello) else {
            panic!("hello")
        };
        assert_eq!(wire.roundabout_exit, 0);
        assert!(wire.start_at.is_none());
        h.conn = h.server.connect();
        let replies = h.server.handle(h.conn, &hello);
        let Ok(S::Welcome(w)) = ocw_protocol::decode_server(&replies[0]) else {
            panic!("welcome")
        };
        assert!(w.resumed && w.wild == Some(true));
        assert!(w.route_id.is_empty() && w.graph_route.is_empty());
        assert!(w.graph_route_text.is_empty() && w.route_file_text.is_empty());
        assert!(w.route_edges.is_none());
        for reply in replies {
            h.receive(&reply);
        }
        h.ride(250.0, 1.0);
        assert!(h.client.resumed() && h.server.session().wild(id));
        no_guidance(&mut h.client);
        assert_eq!(h.client.stats().path_updates, paths);
        h.send(&h.client.restart_message().unwrap());
        h.ride(0.0, 0.5);
        assert!(!h.client.wild() && !h.server.session().wild(id));
        assert_eq!(h.client.course_name(), name);
        if h.client.is_free_ride() {
            assert_eq!(h.client.on_route(), Some(true));
            let (a, b) = h.positions();
            assert!(close(a.position, b.position, 0.5), "{a:?} {b:?}");
        }
    }
}

#[test]
fn wild_ignores_a_stale_path_but_understands_a_legacy_road_reset() {
    let mut h = Harness::route_ride(0);
    h.ride(250.0, 3.0);
    let id = h.client.rider_id().unwrap();
    let net = h.client.free.as_ref().unwrap().net.clone();
    let path = ocw_protocol::path_update(&h.server.session().all_paths()[0], &net);
    wild(&mut h, true);
    let updates = h.client.stats().path_updates;
    h.client.on_path(&path);
    assert_eq!(h.client.stats().path_updates, updates);
    no_guidance(&mut h.client);

    // Prior servers send position changes as resets. A reconnect keeps
    // the local wild setting even though their Welcome has no wild flag.
    let old = v1::Welcome {
        protocol_version: PROTOCOL_VERSION,
        rider_id: id.0,
        free_ride: true,
        resumed: true,
        graph_route: "Grid route".into(),
        ..Default::default()
    };
    h.receive(&encode(&ocw_protocol::server_message(S::Welcome(old))));
    h.client.on_path(&path);
    assert_eq!(h.client.stats().path_updates, updates + 1);
    assert!(
        h.client
            .free
            .as_ref()
            .unwrap()
            .own
            .as_ref()
            .unwrap()
            .plan()
            .is_none()
    );
    no_guidance(&mut h.client);
}

#[test]
fn wild_late_observer_sees_the_rider_without_a_route() {
    let mut h = Harness::route_ride(0);
    h.ride(250.0, 6.0);
    let id = h.client.rider_id().unwrap();
    wild(&mut h, true);
    h.ride(250.0, 2.0);
    let net = h.client.free.as_ref().unwrap().net.clone();
    let mut spectator = ClientCore::free_ride(net.clone(), "Bill Rider", RiderProfile::default())
        .with_route_plan(grid_route(&net));
    let peer = h.server.connect();
    for reply in h.server.handle(peer, &spectator.hello()) {
        spectator.on_server_message(&reply, h.time_s);
    }
    assert!(!spectator.free.as_ref().unwrap().others.contains_key(&id));
    h.client.set_lean(0.5);
    let steer = h.client.steer_message(h.time_s).unwrap();
    h.send(&steer);
    let mut east = false;
    let mut west = false;
    for _ in 0..250 {
        let mut messages = h.server.tick();
        messages.extend(
            h.server
                .take_directed()
                .into_iter()
                .filter_map(|(to, b)| (to == peer).then_some(b)),
        );
        let mut seen = false;
        for msg in messages {
            match ocw_protocol::decode_server(&msg).unwrap() {
                S::Path(path) => assert_ne!(path.rider_id, id.0),
                S::Snapshot(s) => seen |= s.riders.iter().any(|u| u.rider_id == id.0),
                _ => {}
            }
            spectator.on_server_message(&msg, h.time_s);
        }
        if seen {
            let st = h.server.session().rider_state(id).unwrap();
            let expected = h.server.session().track(id).sample(st.distance);
            let fr = spectator.free.as_ref().unwrap();
            let path = fr.others.get(&id).expect("wild rider has a position");
            let actual = path.sample(st.distance);
            assert!(path.plan().is_none());
            assert!(
                close(actual.position, expected.position, 0.05),
                "{actual:?} {expected:?}"
            );
            assert!(
                spectator.route_plan().is_some(),
                "the observer keeps their course"
            );
            east |= actual.direction[0] > 0.99;
            west |= actual.direction[0] < -0.99;
        }
        h.time_s += ocw_core::SIM_DT;
    }
    assert!(east && west);
}

#[test]
fn wild_is_blocked_by_default_for_every_event_even_from_a_held_menu() {
    for spec in [
        ocw_sim::EventSpec::Race {
            laps: Some(1),
            length_m: None,
        },
        ocw_sim::EventSpec::TimeTrial {
            laps: Some(1),
            length_m: None,
        },
        ocw_sim::EventSpec::GroupRide { target_w: None },
    ] {
        let mut h = Harness::new(0, true);
        h.ride(200.0, 1.0);
        wild(&mut h, true);
        h.client.hold_steering();
        h.send(&ClientCore::event_start_message(&spec, Some(0)));
        h.ride(200.0, 0.3);
        h.client.release_steering();
        let id = h.client.rider_id().unwrap();
        for t in [0.2, 6.0] {
            h.ride(200.0, t);
            assert!(!h.client.wild_allowed());
            h.client.set_wild(true);
            assert!(!h.client.wild() && !h.server.session().wild(id));
            assert!(h.client.key_hint().unwrap().contains("event host"));
            assert!(
                h.client
                    .event_view(h.time_s)
                    .unwrap()
                    .lines
                    .iter()
                    .any(|l| Some(l.as_str()) == h.client.key_hint())
            );
            let mut s = v1::SensorSample::default();
            h.client.sample_extras(&mut s);
            assert!(s.steer.is_none_or(|i| !i.wild));
        }
        let rules = ocw_sim::event::Rules {
            allow_wild: true,
            ..Default::default()
        };
        h.send(&ClientCore::event_start_message_organiser(
            &spec,
            Some(0),
            None,
            &rules,
        ));
        h.ride(200.0, 0.3);
        assert!(h.client.wild_allowed());
        wild(&mut h, true);
        h.ride(200.0, 6.0);
        assert!(h.client.wild() && h.server.session().wild(id));
        h.send(&ClientCore::event_cancel_message());
        h.ride(200.0, 0.3);
        assert!(h.client.wild_allowed());
    }
}

#[test]
fn wild_does_not_replace_a_time_trial_ghost_or_show_course_progress() {
    let mut h = Harness::new(0, true);
    let tt = ocw_sim::EventSpec::TimeTrial {
        laps: None,
        length_m: Some(250.0),
    };
    let start = ClientCore::event_start_message_organiser(
        &tt,
        Some(0),
        None,
        &ocw_sim::event::Rules {
            allow_wild: true,
            ..Default::default()
        },
    );
    // A time trial needs a course from the start to the finish to
    // count as a best. A toggle in the pen alone must not spoil it.
    for (wild_at_start, leave_during) in [(true, false), (false, true), (false, false)] {
        h.send(&start);
        h.ride(250.0, 0.5);
        assert!(h.client.wants_ghost().is_some());
        wild(&mut h, true);
        assert!(h.client.wants_ghost().is_none());
        let pen = h.client.event_view(h.time_s).unwrap();
        assert!(!pen.lines.iter().any(|s| s.contains("ghost")));
        if !wild_at_start {
            wild(&mut h, false);
        }
        h.ride(250.0, 9.0);
        if leave_during {
            wild(&mut h, true);
        }
        let was_wild = wild_at_start || leave_during;
        let running = h.client.event_view(h.time_s).unwrap();
        assert_eq!(
            running.lines.iter().any(|s| s.contains("to go")),
            !was_wild,
            "{running:?}"
        );
        assert_eq!(
            running.lines.iter().any(|s| s.contains("ghost")),
            !was_wild,
            "{running:?}"
        );
        if was_wild {
            h.ride(250.0, 1.0);
            wild(&mut h, false);
        }
        // The harness has no one to steer through the upcoming bends.
        h.ride(250.0, 0.2);
        h.client.set_autodrive(true);
        let steer = h.client.steer_message(h.time_s).unwrap();
        h.send(&steer);
        for _ in 0..90 {
            h.ride(250.0, 1.0);
            if h.client.results_showing(h.time_s) {
                break;
            }
        }
        let view = h.client.event_view(h.time_s).unwrap();
        let results = view.results.as_ref().unwrap_or_else(|| {
            panic!(
                "start={wild_at_start}, during={leave_during}, {:?}, {view:?}",
                h.client.state()
            )
        });
        assert!(!results.rows.is_empty());
        assert_eq!(
            results
                .footer
                .iter()
                .any(|s| s.contains("Course best unchanged")),
            was_wild
        );
        assert_eq!(h.client.take_finished_trace().is_some(), !was_wild);
    }
}
