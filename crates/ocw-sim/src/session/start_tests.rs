//! One start place per server (spec 6.1 *One start place*) and the
//! restart on a server (*Restart on a server*): riders joining at once
//! line up in the start formation at the session's start, later joiners
//! too – never on top of someone standing there – and a restart puts a
//! rider back there, standing, on a new path (an own Echo rider with it).

use super::tests::free_session;
use super::*;

/// Where a rider is in the world (x, z).
fn xz(s: &Session, id: RiderId) -> [f64; 2] {
    let st = s.rider_state(id).unwrap();
    let p = s
        .track(id)
        .sample(st.distance)
        .offset_position(st.lateral_offset);
    [p[0], p[2]]
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// The start point of the free session (vertex 1 at x = 300, 50 m east).
const START: [f64; 2] = [350.0, 0.0];

/// No two of `ids` stand closer than a bike's footprint (along the road
/// east-west here: 2.2 m along or 0.9 m across).
fn assert_apart(s: &Session, ids: &[RiderId]) {
    for (i, a) in ids.iter().enumerate() {
        for b in &ids[i + 1..] {
            let (pa, pb) = (xz(s, *a), xz(s, *b));
            let along = (pa[0] - pb[0]).abs();
            let across = (pa[1] - pb[1]).abs();
            assert!(
                along >= START_CLEAR_ALONG_M - 1e-6 || across >= START_CLEAR_ACROSS_M - 1e-6,
                "{a} at {pa:?} and {b} at {pb:?} overlap"
            );
        }
    }
}

fn pedal(s: &mut Session, id: RiderId, seq: u32, watts: f64) {
    s.apply_input(
        id,
        seq,
        RiderInput {
            power_w: watts,
            ..Default::default()
        },
    );
}

fn ride(s: &mut Session, seconds: f64) {
    for _ in 0..(seconds / SIM_DT) as usize {
        s.step();
    }
}

#[test]
fn riders_joining_at_once_start_in_formation_at_the_one_start() {
    let mut s = free_session();
    let ids: Vec<RiderId> = (0..5)
        .map(|i| s.add_rider(format!("r{i}"), RiderProfile::default()))
        .collect();
    for id in &ids {
        assert!(dist(xz(&s, *id), START) < 10.0, "{id} {:?}", xz(&s, *id));
        // On the driving side (right of the centre, +z riding east).
        assert!(s.rider_state(*id).unwrap().lateral_offset > 0.0);
    }
    assert_apart(&s, &ids);
}

#[test]
fn later_joiners_start_there_too_and_never_on_someone_standing_there() {
    let mut s = free_session();
    let first = s.add_rider("Ada Rider", RiderProfile::default());
    ride(&mut s, 2.0);
    // Ada stands at the start (no power); Bea joins later: next to her.
    let bea = s.add_rider("Bea Climber", RiderProfile::default());
    assert!(dist(xz(&s, bea), START) < 10.0);
    assert_apart(&s, &[first, bea]);
    // Ada rides away: the front row's centre is free again for Cleo.
    pedal(&mut s, first, 1, 300.0);
    ride(&mut s, 30.0);
    assert!(dist(xz(&s, first), START) > 50.0);
    let cleo = s.add_rider("Cleo Sprinter", RiderProfile::default());
    assert!(dist(xz(&s, cleo), START) < 3.0, "{:?}", xz(&s, cleo));
    assert_apart(&s, &[bea, cleo]);
    // Many more while Bea and Cleo stand there: all near the start,
    // nobody on anybody (rows behind, then ahead of the start).
    let mut standing = vec![bea, cleo];
    for i in 0..30 {
        standing.push(s.add_rider(format!("rider {i}"), RiderProfile::default()));
        ride(&mut s, 0.1);
    }
    for id in &standing {
        assert!(dist(xz(&s, *id), START) < 60.0, "{id} {:?}", xz(&s, *id));
    }
    assert_apart(&s, &standing);
}

/// An own Echo rider (spec 7 *Echo bot*) rides beside its owner from the
/// start, takes no formation place from anybody, and goes back to the
/// start with its owner on a restart (its restart count with it).
#[test]
fn an_echo_rider_starts_and_restarts_with_its_owner() {
    let mut s = free_session();
    let me = s.add_rider("Ada Rider", RiderProfile::default());
    let echo = s.place_echo("Echo", me).expect("an Echo rider");
    assert!(
        dist(xz(&s, echo), START) < 10.0,
        "beside its owner at the start"
    );
    pedal(&mut s, me, 1, 300.0);
    ride(&mut s, 30.0);
    let bea = s.add_rider("Bea Climber", RiderProfile::default());
    assert_apart(&s, &[me, bea]);
    assert!(dist(xz(&s, echo), START) > 100.0, "it rode along");
    s.restart_rider(me).unwrap();
    ride(&mut s, 0.1);
    assert!(dist(xz(&s, echo), START) < 10.0, "back with its owner");
    assert!(dist(xz(&s, echo), xz(&s, me)) < 6.0);
    assert_eq!(s.restarts(echo), s.restarts(me));
}

#[test]
fn a_restart_goes_back_to_the_start_standing_on_a_new_path() {
    let mut s = free_session();
    let me = s.add_rider("Ada Rider", RiderProfile::default());
    let bea = s.add_rider("Bea Climber", RiderProfile::default());
    s.take_path_changes();
    pedal(&mut s, me, 1, 300.0);
    ride(&mut s, 60.0);
    let before = s.rider_state(me).unwrap();
    assert!(before.distance > 300.0, "{before:?}");
    assert_eq!(s.restarts(me), 0);
    s.restart_rider(me).unwrap();
    let st = s.rider_state(me).unwrap();
    assert_eq!(st.speed, 0.0);
    assert!(
        st.distance < 1.0,
        "the ride's distance starts again: {st:?}"
    );
    assert!(dist(xz(&s, me), START) < 10.0, "{:?}", xz(&s, me));
    assert_eq!(s.restarts(me), 1);
    assert_eq!(s.restarts(bea), 0);
    // Bea stands at the start: Ada is put next to her, not on her.
    assert_apart(&s, &[me, bea]);
    // The clients get the new path as a whole.
    let changes = s.take_path_changes();
    let mine = changes.iter().find(|c| c.rider == me).expect("a new path");
    assert!(mine.reset);
    assert!(changes.iter().all(|c| c.rider == me));
    // A ghost for the first seconds, as a joining rider.
    assert!(!s.riders[&me].solid);
    // It rides on from there.
    ride(&mut s, 10.0);
    assert!(s.rider_state(me).unwrap().distance > 10.0);
}

#[test]
fn restarts_are_refused_for_bots_unicorns_and_during_an_event() {
    let mut s = Session::new(Route::test_loop());
    let bot = s.add_bot("bot", 200.0);
    let me = s.add_rider("Ada Rider", RiderProfile::default());
    assert!(s.restart_rider(bot).is_err());
    assert!(s.restart_rider(RiderId(99)).is_err());
    s.start_event(EventSpec::Race {
        laps: Some(1),
        length_m: None,
    })
    .unwrap();
    let e = s.restart_rider(me).unwrap_err();
    assert!(e.contains("event"), "{e}");
    s.cancel_event();
    assert!(s.restart_rider(me).is_ok());
    assert_eq!(s.restarts(me), 1);
}

#[test]
fn a_restart_on_a_route_goes_back_to_its_start() {
    let mut s = Session::new(Route::test_loop()).with_start(500.0);
    let me = s.add_rider("Ada Rider", RiderProfile::default());
    let start = s.rider_state(me).unwrap().distance;
    pedal(&mut s, me, 1, 300.0);
    ride(&mut s, 30.0);
    assert!(s.rider_state(me).unwrap().distance > start + 100.0);
    s.restart_rider(me).unwrap();
    let st = s.rider_state(me).unwrap();
    assert!((st.distance - start).abs() < 1e-9, "{st:?}");
    assert_eq!(st.speed, 0.0);
}

/// The rider's setting for roundabouts (spec 2.2.1 *Off the roundabout*)
/// is on every path they get: at the join, after a restart, a teleport and
/// a U-turn in wild mode; bots and unknown riders have none of their own.
#[test]
fn every_new_path_keeps_the_choice_for_roundabouts() {
    let mut s = free_session();
    let me = s.add_rider_choosing("Ada Rider", RiderProfile::default(), RingExit::Random, 11);
    let rule = RingRule::of_rider(RingExit::Random, 11, me.0);
    assert_ne!(rule, RingRule::of_rider(RingExit::Random, 11, me.0 + 1));
    let on_path = |s: &Session| s.path(me).unwrap().ring_rule();
    assert_eq!(on_path(&s), rule);
    s.restart_rider(me).unwrap();
    assert_eq!(on_path(&s), rule);
    assert!(s.teleport_to(me, 900.0, 0.0));
    assert_eq!(on_path(&s), rule);
    let d = s.rider_state(me).unwrap().distance;
    let turned = s.path(me).unwrap().turned_round(d).unwrap();
    assert_eq!(turned.ring_rule(), rule);
    assert!(s.set_roundabout_exit(me, RingExit::First, 11, Some(3)));
    assert_eq!(s.roundabout_exit(me), Some(RingExit::First));
    assert_eq!(on_path(&s).exit, RingExit::First);
    let bot = s.add_bot("Bot", 150.0);
    assert!(!s.set_roundabout_exit(bot, RingExit::First, 11, None));
    assert_eq!(s.roundabout_exit(bot), Some(RingExit::Straight));
    let bea = s.add_rider("Bea Climber", RiderProfile::default());
    assert_eq!(s.roundabout_exit(bea), Some(RingExit::Straight));
}
