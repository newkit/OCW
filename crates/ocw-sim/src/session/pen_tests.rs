//! The start pen of a scheduled event (spec 6.2 *Start pen*, Q1 (c)): the
//! riders there line up first come, first served, are held until GO
//! whatever they pedal, and a rider joining before GO is added behind
//! everyone already there.

use super::*;
use crate::event::Phase;

fn pedal(s: &mut Session, id: RiderId, watts: f64, seq: u32) {
    s.apply_input(
        id,
        seq,
        RiderInput {
            power_w: watts,
            ..Default::default()
        },
    );
}

fn steps(s: &mut Session, seconds: f64) {
    for _ in 0..(seconds / SIM_DT).round() as usize {
        s.step();
    }
}

/// A two-minute pen on the test loop, four riders already riding when it
/// opens, joined as Ada, Bea, Cy, Dee.
fn pen() -> (Session, Vec<RiderId>) {
    let mut s = Session::new(Route::test_loop()).with_start(300.0);
    let ids: Vec<RiderId> = ["Ada Rider", "Bea Climber", "Cy Sprinter", "Dee Rouleur"]
        .iter()
        .map(|n| s.add_rider(*n, RiderProfile::default()))
        .collect();
    for (i, id) in ids.iter().enumerate() {
        pedal(&mut s, *id, 150.0 + 20.0 * i as f64, 1);
    }
    steps(&mut s, 20.0);
    let ticks = (120.0 / SIM_DT) as u64;
    s.start_event_with_countdown(
        EventSpec::Race {
            laps: None,
            length_m: Some(800.0),
        },
        ticks,
    )
    .unwrap();
    (s, ids)
}

/// How far behind the start line a rider stands (m; 0 = the front row).
fn back(s: &Session, id: RiderId) -> f64 {
    let ev = s.event().unwrap();
    let lap = s.route().length();
    let d = s.rider_state(id).unwrap().distance;
    // On the loop the line is one lap in; a rider just behind it is a
    // little less than a lap in.
    (ev.start_line_m - d).rem_euclid(lap)
}

#[test]
fn the_pen_fills_first_come_first_served() {
    let (s, ids) = pen();
    let ev = s.event().unwrap();
    assert_eq!(ev.phase, Phase::Countdown);
    assert_eq!(ev.go_tick - ev.countdown_tick, (120.0 / SIM_DT) as u64);
    assert_eq!(
        ev.entrants.iter().map(|e| e.id).collect::<Vec<_>>(),
        ids,
        "the entrants in the order they came"
    );
    // The first to come has the front row's centre; nobody who came later
    // stands ahead of anyone who came before.
    let width = s.start_width();
    for (slot, id) in ids.iter().enumerate() {
        let (want, _) = formation_slot(slot, width);
        assert!((back(&s, *id) - want).abs() < 1e-6, "{id}: slot {slot}");
    }
    for w in ids.windows(2) {
        assert!(back(&s, w[0]) <= back(&s, w[1]) + 1e-9);
    }
    assert_eq!(back(&s, ids[0]), 0.0);
}

#[test]
fn nobody_rides_off_before_go_whatever_they_pedal() {
    let (mut s, ids) = pen();
    let at: Vec<f64> = ids
        .iter()
        .map(|id| s.rider_state(*id).unwrap().distance)
        .collect();
    // 300 W from every trainer through the whole pen.
    for id in &ids {
        pedal(&mut s, *id, 300.0, 2);
    }
    steps(&mut s, 119.9);
    assert_eq!(s.event().unwrap().phase, Phase::Countdown);
    for (id, d) in ids.iter().zip(&at) {
        let st = s.rider_state(*id).unwrap();
        assert_eq!((st.distance, st.speed), (*d, 0.0), "{id} held");
    }
    let progress: Vec<f64> = s.event_standings().iter().map(|r| r.progress_m).collect();
    assert!(progress.iter().all(|p| *p <= 0.0), "{progress:?}");
    // GO: they ride.
    steps(&mut s, 2.0);
    assert_eq!(s.event().unwrap().phase, Phase::Running);
    for (id, d) in ids.iter().zip(&at) {
        assert!(s.rider_state(*id).unwrap().distance > *d, "{id} rides");
    }
}

#[test]
fn a_late_joiner_goes_to_the_back_of_the_pen() {
    let (mut s, ids) = pen();
    steps(&mut s, 60.0);
    let late = s.add_rider("Eve Grimpeur", RiderProfile::default());
    let ev = s.event().unwrap();
    assert_eq!(
        ev.entrants.last().map(|e| e.id),
        Some(late),
        "in the field, last"
    );
    assert_eq!(ev.entrants.len(), 5);
    let behind = ids.iter().map(|id| back(&s, *id)).fold(0.0, f64::max);
    assert!(
        back(&s, late) >= behind - 1e-9,
        "behind everyone already there"
    );
    // A bot coming now goes behind the late rider.
    let bot = s.add_bot("Bot 1", 200.0);
    assert_eq!(s.event().unwrap().entrants.last().map(|e| e.id), Some(bot));
    assert!(back(&s, bot) >= back(&s, late) - 1e-9);
    // Held too, 300 W or not.
    let d = s.rider_state(late).unwrap().distance;
    pedal(&mut s, late, 300.0, 1);
    steps(&mut s, 30.0);
    assert_eq!(s.rider_state(late).unwrap().distance, d);
    // After GO nobody is added any more.
    steps(&mut s, 31.0);
    assert_eq!(s.event().unwrap().phase, Phase::Running);
    let after = s.add_rider("Fay Late", RiderProfile::default());
    assert!(s.event().unwrap().entrant(after).is_none());
}
