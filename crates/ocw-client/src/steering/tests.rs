//! The steering core against a recorded-style fixture: a synthetic sweep
//! made from the numbers measured on the user's plate (2026-12-11): rest
//! centres −2.2 … +1.7°, full left −32.5 … −33°, full right +34.0 …
//! +34.4°, ±0.3° jitter at rest, ~33 angles per second.

use std::time::Duration;

use ocw_devices::{DeviceEvent, SerialNo, SteererInfo};

use super::*;

/// Samples per second after the handshake.
const HZ: f64 = 33.0;

/// A deterministic ±`amp` jitter (a small LCG).
struct Jitter(u64);

impl Jitter {
    fn next(&mut self, amp: f64) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as f64 / (1u64 << 31) as f64 * 2.0 - 1.0) * amp
    }
}

/// The fixture: (time s, raw degrees) – segments of (target, seconds),
/// moving linearly to each target over `move_s` and holding it with
/// jitter.
fn sweep(segments: &[(f64, f64)], move_s: f64, seed: u64) -> Vec<(f64, f64)> {
    let mut j = Jitter(seed);
    let mut out = Vec::new();
    let mut t = 0.0;
    let mut at = segments[0].0;
    for &(target, hold) in segments {
        let from = at;
        let n_move = (move_s * HZ) as usize;
        for i in 0..n_move {
            let f = (i + 1) as f64 / n_move as f64;
            out.push((t, from + (target - from) * f));
            t += 1.0 / HZ;
        }
        for _ in 0..(hold * HZ) as usize {
            out.push((t, target + j.next(0.3)));
            t += 1.0 / HZ;
        }
        at = target;
    }
    out
}

fn plate(serial: &str) -> Steerer {
    let mut s = Steerer::new();
    s.on_event(&DeviceEvent::Steerer(SteererInfo {
        serial: SerialNo::new(serial),
        battery_pct: Some(39),
        unlocked: true,
    }));
    s
}

fn feed(s: &mut Steerer, samples: &[(f64, f64)]) {
    for &(t, d) in samples {
        s.on_event(&DeviceEvent::Steering {
            angle_deg: d,
            timestamp: Duration::from_secs_f64(t),
        });
    }
}

/// The measured plate: centre −0.7, full left −32.8, full right +34.2.
fn measured_calibration() -> Calibration {
    Calibration::validate(-0.7, -32.8, 34.2).unwrap()
}

#[test]
fn guided_calibration_of_the_measured_sweep() {
    let mut s = plate("ES-ADA-0001");
    s.tick(0.0);
    feed(&mut s, &sweep(&[(-0.7, 0.5)], 0.0, 1));
    s.tick(0.1);
    s.start_calibration().unwrap();
    assert_eq!(
        s.calibration_state(),
        Some(WizardState::Waiting(CalStep::Straight))
    );
    // Straight 2.6 s (0.5 s to be still, 2 s held), wiggle, full left,
    // full right – with jitter.
    let samples = sweep(
        &[
            (-0.7, 2.8),
            (5.0, 0.3),
            (-4.0, 0.3),
            (-32.8, 3.0),
            (34.2, 3.0),
        ],
        0.3,
        2,
    );
    let mut steps = Vec::new();
    for &(t, d) in &samples {
        feed(&mut s, &[(t + 1.0, d)]);
        if let Some(WizardState::Holding(step, _)) = s.calibration_state()
            && steps.last() != Some(&step)
        {
            steps.push(step);
        }
    }
    assert_eq!(
        steps,
        vec![CalStep::Straight, CalStep::Left, CalStep::Right]
    );
    let Some(WizardState::Done(c)) = s.calibration_state() else {
        panic!("{:?}", s.calibration_state())
    };
    assert!((c.centre_deg + 0.7).abs() < 0.15, "{c:?}");
    assert!((c.left_deg + 32.8).abs() < 0.15, "{c:?}");
    assert!((c.right_deg - 34.2).abs() < 0.15, "{c:?}");
    // Stored per plate, saved by the app.
    assert!(s.take_calibrations_changed());
    assert!(!s.take_calibrations_changed());
    let text = s.calibrations_text();
    assert!(text.starts_with("ES-ADA-0001=-0."), "{text}");
    let back = Calibrations::parse(&text).get("ES-ADA-0001").unwrap();
    let c = s.calibration().unwrap();
    assert!((back.centre_deg - c.centre_deg).abs() <= 0.05);
    assert!((back.left_deg - c.left_deg).abs() <= 0.05);
    assert!((back.right_deg - c.right_deg).abs() <= 0.05);
    // Steering is straight while calibrating, not afterwards.
    assert!(!s.calibrating());
}

#[test]
fn calibration_rules_reject_short_sides_and_an_off_centre() {
    assert!(Calibration::validate(0.0, -15.0, 15.0).is_ok());
    assert!(
        Calibration::validate(0.0, -14.9, 30.0)
            .unwrap_err()
            .contains("left")
    );
    assert!(
        Calibration::validate(0.0, -30.0, 14.0)
            .unwrap_err()
            .contains("right")
    );
    assert!(
        Calibration::validate(8.5, -30.0, 30.0)
            .unwrap_err()
            .contains("centre")
    );
    assert!(Calibration::validate(-8.0, -30.0, 30.0).is_ok());
    // In the wizard: the bars held at +9° for "straight" fail at once.
    let mut w = Wizard::new();
    let mut end = None;
    for &(t, d) in &sweep(&[(9.0, 3.0)], 0.0, 3) {
        end = end.or(w.feed(t, d));
    }
    assert!(
        matches!(end, Some(WizardState::Failed(ref e)) if e.contains("centre")),
        "{end:?}"
    );
}

#[test]
fn each_step_waits_for_still_bars_in_the_right_place() {
    let mut w = Wizard::new();
    // Moving bars (a 2° wiggle every few samples) never start the hold.
    for i in 0..200 {
        let t = i as f64 / HZ;
        let d = if (i / 3) % 2 == 0 { 1.0 } else { -1.0 };
        assert!(w.feed(t, d).is_none());
        assert_eq!(w.state(), WizardState::Waiting(CalStep::Straight));
    }
    // Still: the hold starts, and a move restarts it.
    let mut t = 200.0 / HZ;
    for _ in 0..30 {
        w.feed(t, 0.2);
        t += 1.0 / HZ;
    }
    assert!(matches!(
        w.state(),
        WizardState::Holding(CalStep::Straight, _)
    ));
    w.feed(t, 3.0);
    assert_eq!(w.state(), WizardState::Waiting(CalStep::Straight));
    for _ in 0..(3.0 * HZ) as usize {
        t += 1.0 / HZ;
        w.feed(t, 0.2);
    }
    assert_eq!(w.state(), WizardState::Waiting(CalStep::Left));
    // Still but not turned far enough left: it keeps waiting.
    for _ in 0..(3.0 * HZ) as usize {
        t += 1.0 / HZ;
        assert!(w.feed(t, -10.0).is_none());
    }
    assert_eq!(w.state(), WizardState::Waiting(CalStep::Left));
}

#[test]
fn calibration_scales_each_side_to_full_lock() {
    let mut s = plate("ES-BEA-0002");
    s.calibrations.insert("ES-BEA-0002", measured_calibration());
    s.settings.dead_zone_deg = 0.0;
    assert!((s.correct(-0.7)).abs() < 1e-9);
    assert!((s.correct(-32.8) + FULL_LOCK_DEG).abs() < 1e-9);
    assert!((s.correct(34.2) - FULL_LOCK_DEG).abs() < 1e-9);
    // Half way on each side is half the lock.
    assert!((s.correct(-0.7 - 16.05) + FULL_LOCK_DEG / 2.0).abs() < 1e-9);
    assert!((s.correct(-0.7 + 17.45) - FULL_LOCK_DEG / 2.0).abs() < 1e-9);
    // Sensitivity and invert.
    s.set_settings(SteerSettings {
        sensitivity_pct: 200.0,
        dead_zone_deg: 0.0,
        invert: true,
    });
    assert!((s.correct(34.2) + 2.0 * FULL_LOCK_DEG).abs() < 1e-9);
    s.set_settings(SteerSettings {
        sensitivity_pct: 10.0,
        dead_zone_deg: 9.0,
        invert: false,
    });
    assert_eq!(s.settings().sensitivity_pct, 50.0);
    assert_eq!(s.settings().dead_zone_deg, DEAD_ZONE_MAX_DEG);
    // Without a calibration: raw minus the centre, unscaled.
    let mut u = plate("ES-NEW-0003");
    u.settings.dead_zone_deg = 0.0;
    assert_eq!(u.correct(10.0), 10.0);
}

#[test]
fn dead_zone_is_continuous_and_rises_from_zero() {
    for dz in [0.0, 0.5, 2.5, 6.0] {
        let mut prev = dead_zone(-40.0, dz);
        let mut x = -40.0;
        while x < 40.0 {
            x += 0.001;
            let y = dead_zone(x, dz);
            assert!((y - prev).abs() <= 0.0011, "dz {dz}: jump at {x}");
            assert!(y >= prev - 1e-12, "dz {dz}: not monotone at {x}");
            prev = y;
        }
        assert_eq!(dead_zone(dz * 0.99, dz), 0.0);
        assert!((dead_zone(30.0, dz) - (30.0 - 1.5 * dz)).abs() < 1e-9);
        assert_eq!(dead_zone(-30.0, dz), -dead_zone(30.0, dz));
    }
    // Rising smoothly: the slope just past the edge is small.
    let dz = 2.5;
    assert!(dead_zone(dz + 0.1, dz) < 0.01);
    // At rest the measured jitter stays inside the default zone.
    let mut s = plate("ES-ADA-0001");
    s.tick(0.0);
    feed(&mut s, &sweep(&[(0.1, 2.0)], 0.0, 4));
    s.tick(2.0);
    assert_eq!(s.output(2.0).delta_deg, 0.0);
}

#[test]
fn smoothing_follows_a_step_within_two_samples() {
    let mut s = plate("ES-ADA-0001");
    s.settings.dead_zone_deg = 0.0;
    s.ride_centre = Some(0.0);
    s.auto_centred = true;
    let dt = 1.0 / HZ;
    for i in 0..10 {
        s.on_sample(0.0, i as f64 * dt);
    }
    s.tick(0.0);
    s.on_sample(20.0, 10.0 * dt);
    s.tick(0.01);
    let one = s.output(0.01).delta_deg;
    s.on_sample(20.0, 11.0 * dt);
    s.tick(0.02);
    let two = s.output(0.02).delta_deg;
    assert!(one > 0.0 && one < 10.0, "{one}");
    assert!(two >= 10.0, "half the step within two samples: {two}");
    for i in 12..20 {
        s.on_sample(20.0, i as f64 * dt);
    }
    assert!((s.correct(s.smoothed.unwrap()) - 20.0).abs() < 0.5);
}

#[test]
fn auto_centre_at_connect_only_near_the_stored_centre() {
    // Stored centre −0.7; the plate rests at +1.7 (as measured after a
    // return): taken for the ride.
    let mut s = plate("ES-ADA-0001");
    s.calibrations.insert("ES-ADA-0001", measured_calibration());
    feed(&mut s, &sweep(&[(1.7, 1.3)], 0.0, 5));
    assert!((s.centre() - 1.7).abs() < 0.2, "{}", s.centre());
    // A reconnect with the bars held turned (8° off): not taken.
    let mut s = plate("ES-ADA-0001");
    s.calibrations.insert("ES-ADA-0001", measured_calibration());
    feed(&mut s, &sweep(&[(7.5, 1.5)], 0.0, 6));
    assert!((s.centre() + 0.7).abs() < 1e-9, "{}", s.centre());
    // Moving bars: no centre yet.
    let mut s = plate("ES-ADA-0001");
    s.calibrations.insert("ES-ADA-0001", measured_calibration());
    let moving: Vec<(f64, f64)> = (0..60)
        .map(|i| (i as f64 / HZ, (i as f64 * 0.4).sin() * 3.0))
        .collect();
    feed(&mut s, &moving);
    assert!((s.centre() + 0.7).abs() < 1e-9);
    // A connect event starts it again.
    assert!(s.on_event(&DeviceEvent::Connected {
        kind: ocw_devices::ble::sterzo::KIND
    }));
    assert!(!s.auto_centred);
}

#[test]
fn slow_drift_moves_the_centre_a_tenth_toward_rest() {
    let mut s = plate("ES-ADA-0001");
    s.ride_centre = Some(0.0);
    s.auto_centred = true;
    // Resting at +2.0 (inside the ±4° band) for 5 s: 10 % of the way.
    feed(&mut s, &sweep(&[(2.0, 5.2)], 0.0, 7));
    assert!((s.centre() - 0.2).abs() < 0.05, "{}", s.centre());
    // Riding a curve (outside the band) does not move it.
    let before = s.centre();
    let t0 = 6.0;
    let curve: Vec<(f64, f64)> = (0..(6.0 * HZ) as usize)
        .map(|i| (t0 + i as f64 / HZ, 8.0))
        .collect();
    feed(&mut s, &curve);
    assert_eq!(s.centre(), before);
}

#[test]
fn lean_follows_the_bicycle_rule_with_the_cap() {
    // 2° at 8 m/s: κ = tan 2° / 1 m, a = v² κ = 2.24 m/s² < 0.6 g.
    let l = lean_for(2.0, 8.0);
    let k = 2f64.to_radians().tan();
    assert!((l - (64.0 * k / 9.81).atan()).abs() < 1e-12);
    // The server rides exactly that curve.
    assert!((curvature_of_lean(l, 8.0) - k).abs() < 1e-9);
    // Hard over at speed: capped at 0.6 g, both ways.
    let cap = MAX_LATERAL_G.atan();
    assert!((lean_for(30.0, 12.0) - cap).abs() < 1e-12);
    assert!((lean_for(-30.0, 12.0) + cap).abs() < 1e-12);
    // Standing still: upright.
    assert_eq!(lean_for(20.0, 0.0), 0.0);
    // Monotone in the angle below the cap.
    assert!(lean_for(1.0, 5.0) < lean_for(2.0, 5.0));
}

#[test]
fn readings_that_stop_hold_then_go_straight_and_lost() {
    let mut s = plate("ES-ADA-0001");
    s.settings.dead_zone_deg = 0.0;
    s.ride_centre = Some(0.0);
    s.auto_centred = true;
    assert_eq!(s.output(0.0).link, SteerLink::Off);
    feed(&mut s, &sweep(&[(10.0, 0.5)], 0.0, 8));
    s.tick(10.0);
    let live = s.output(10.2);
    assert_eq!(live.link, SteerLink::Live);
    assert!((live.delta_deg - 10.0).abs() < 0.5);
    // 0.5 s without readings: held.
    let held = s.output(10.6);
    assert_eq!(held.link, SteerLink::Holding);
    assert_eq!(held.delta_deg, live.delta_deg);
    // 1.5 s: straight, lost.
    let lost = s.output(11.5);
    assert_eq!(lost.link, SteerLink::Lost);
    assert_eq!(lost.delta_deg, 0.0);
    assert!(s.status(11.5).starts_with("Steering lost"));
    // Readings again: live.
    feed(&mut s, &[(20.0, 10.0)]);
    s.tick(12.0);
    assert_eq!(s.output(12.0).link, SteerLink::Live);
}

#[test]
fn battery_warning_under_twenty_percent() {
    let mut s = plate("ES-ADA-0001");
    assert!(!s.battery_low());
    s.on_event(&DeviceEvent::Steerer(SteererInfo {
        battery_pct: Some(19),
        ..s.info()
    }));
    assert!(s.battery_low());
    assert!(s.status(0.0).contains("battery 19 % (low"));
}

#[test]
fn calibrations_text_round_trips_and_drops_bad_entries() {
    let mut c = Calibrations::default();
    assert_eq!(c.to_text(), "none");
    assert!(Calibrations::parse("none").is_empty());
    assert!(Calibrations::parse("Ada Headset").is_empty());
    c.insert("ES;1=2", measured_calibration());
    c.insert("B", Calibration::validate(1.0, -30.0, 31.0).unwrap());
    let t = c.to_text();
    assert_eq!(t, "B=1.0/-30.0/31.0;ES12=-0.7/-32.8/34.2");
    assert_eq!(Calibrations::parse(&t), c);
    // Out of the rules or broken: dropped.
    assert_eq!(Calibrations::parse("X=9/-30/30;Y=1/2;Z=0/-20/20").len(), 1);
    assert!(t.len() <= crate::settings::MAX_TEXT_LEN);
}

#[test]
fn a_held_steer_chooses_a_side_once() {
    let mut g = ExitGesture::default();
    assert_eq!(g.feed(5.0, 0.0), None);
    assert_eq!(g.feed(5.0, 0.2), None);
    assert_eq!(g.feed(5.0, 0.26), Some(Side::Right));
    // Held on: no second choice; back to straight arms it again.
    assert_eq!(g.feed(6.0, 1.0), None);
    assert_eq!(g.feed(0.5, 1.1), None);
    assert_eq!(g.feed(-5.0, 1.2), None);
    assert_eq!(g.feed(-5.0, 1.5), Some(Side::Left));
    // A short flick does nothing.
    assert_eq!(g.feed(0.0, 2.0), None);
    assert_eq!(g.feed(6.0, 2.1), None);
    assert_eq!(g.feed(0.0, 2.2), None);
    assert_eq!(g.feed(6.0, 2.3), None);
    assert_eq!(g.feed(6.0, 2.4), None);
}
