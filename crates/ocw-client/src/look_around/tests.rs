//! Event series as an iPhone and an Android phone send them, in all four
//! screen rotations: the phone is simulated from where its back really
//! points, the view must look there.

use super::*;

/// Vaduz, in a grid turned a little.
const PLACE: Bearings = Bearings {
    declination_deg: 3.6,
    grid_north_deg: -1.2,
    start_deg: 0.0,
};
const DT: f64 = 1.0 / 60.0;

/// The attitude (device → true ground) of a phone whose back looks at
/// azimuth `az` and elevation `el`, its picture upright with the screen
/// turned by `screen`, leaning `roll` to the right.
fn held(az: f64, el: f64, roll: f64, screen: f64) -> DQuat {
    clockwise(az)
        * DQuat::from_rotation_x((90.0 + el).to_radians())
        * DQuat::from_rotation_z((screen - roll).to_radians())
}

/// alpha, beta, gamma of an attitude (beta −180 … 180, gamma −90 … 90, as
/// the browsers give them).
fn angles(q: DQuat) -> (f64, f64, f64) {
    let m = DMat3::from_quat(q);
    // Row, column of R = Rz(alpha) Rx(beta) Ry(gamma).
    let r = |i: usize, j: usize| m.col(j)[i];
    if r(2, 1).abs() > 1.0 - 1e-12 {
        // Exactly upright: alpha and gamma turn about the same axis.
        let alpha = r(1, 0).atan2(r(0, 0)).to_degrees().rem_euclid(360.0);
        return (alpha, 90f64.copysign(r(2, 1)), 0.0);
    }
    let mut beta = r(2, 1).clamp(-1.0, 1.0).asin();
    let mut gamma = (-r(2, 0)).atan2(r(2, 2));
    let mut alpha = (-r(0, 1)).atan2(r(1, 1));
    if gamma.abs() > std::f64::consts::FRAC_PI_2 {
        // The other solution, with gamma in its range.
        let pi = std::f64::consts::PI;
        beta = if beta >= 0.0 { pi - beta } else { -pi - beta };
        gamma -= pi.copysign(gamma);
        alpha += pi;
    }
    (
        alpha.to_degrees().rem_euclid(360.0),
        beta.to_degrees(),
        gamma.to_degrees(),
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phone {
    Android,
    /// Its relative north lies this far off (degrees).
    IPhone(f64),
}

fn reading(phone: Phone, q: DQuat, compass_noise: f64) -> Reading {
    // The phone's own north: magnetic or any.
    let magnetic = clockwise(-PLACE.declination_deg) * q;
    let (frame, compass) = match phone {
        Phone::Android => (magnetic, None),
        Phone::IPhone(off) => {
            let top = magnetic * DVec3::Y;
            let axis = if top.z.abs() < std::f64::consts::FRAC_1_SQRT_2 {
                top
            } else {
                magnetic * DVec3::NEG_Z
            };
            let c = Compass {
                heading_deg: (azimuth_deg(axis) + compass_noise).rem_euclid(360.0),
                accuracy_deg: 10.0,
            };
            (clockwise(off) * magnetic, Some(c))
        }
    };
    let (alpha, beta, gamma) = angles(frame);
    Reading {
        alpha,
        beta,
        gamma,
        absolute: phone == Phone::Android,
        compass,
    }
}

/// The view's true azimuth and elevation, and its lean (0: level horizon).
fn seen(l: &Look) -> (f64, f64, f64) {
    let [x, y, z] = l.look;
    let az = short_way_deg(x.atan2(-z).to_degrees() - PLACE.grid_north_deg);
    let right = DVec3::from(l.look).cross(DVec3::from(l.up));
    (az, y.asin().to_degrees(), right.y.asin().to_degrees())
}

/// Angle between the seen and the wanted direction.
fn off_deg(l: &Look, az: f64, el: f64) -> f64 {
    let (az, el) = ((az + PLACE.grid_north_deg).to_radians(), el.to_radians());
    let want = DVec3::new(az.sin() * el.cos(), el.sin(), -az.cos() * el.cos());
    DVec3::from(l.look).angle_between(want).to_degrees()
}

const PHONES: [Phone; 3] = [Phone::Android, Phone::IPhone(0.0), Phone::IPhone(137.0)];
const SCREENS: [f64; 4] = [0.0, 90.0, 180.0, 270.0];

#[test]
fn the_event_angles_mean_what_the_browsers_say() {
    let mut b = PLACE;
    (b.declination_deg, b.grid_north_deg) = (0.0, 0.0);
    // (alpha, beta, gamma, screen) → look, picture's upper edge.
    let cases = [
        // Flat on the table, top edge north: down at the ground, north up.
        ((0.0, 0.0, 0.0, 0.0), [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]),
        // Upright: north, and with alpha 90 west.
        ((0.0, 90.0, 0.0, 0.0), [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
        ((90.0, 90.0, 0.0, 0.0), [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        // Overhead: at the sky.
        ((0.0, 180.0, 0.0, 0.0), [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        // On its left side (top edge to the left), facing north.
        ((90.0, 0.0, -90.0, 90.0), [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
        // On its right side, facing north.
        ((270.0, 0.0, 90.0, 270.0), [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
    ];
    for ((alpha, beta, gamma, screen), look, up) in cases {
        let mut l = LookAround::new();
        l.set_screen(screen);
        l.read(&Reading {
            alpha,
            beta,
            gamma,
            absolute: true,
            compass: None,
        });
        let got = l.step(DT, &b);
        let near = |a: [f64; 3], b: [f64; 3]| DVec3::from(a).distance(DVec3::from(b)) < 1e-9;
        assert!(near(got.look, look), "{alpha} {beta} {gamma}: {got:?}");
        assert!(near(got.up, up), "{alpha} {beta} {gamma}: {got:?}");
    }
}

#[test]
fn it_looks_where_the_phone_points_in_every_rotation() {
    for phone in PHONES {
        for screen in SCREENS {
            for az in [0.0, 45.0, 90.0, 180.0, 270.0, 359.0] {
                for el in [-60.0, -20.0, 0.0, 20.0, 50.0] {
                    let mut l = LookAround::new();
                    l.set_screen(screen);
                    let r = reading(phone, held(az, el, 0.0, screen), 0.0);
                    l.read(&r);
                    let v = l.step(DT, &PLACE);
                    let off = off_deg(&v, az, el);
                    assert!(off < 1e-6, "{phone:?} {screen} {az} {el}: {off}");
                    assert!(seen(&v).2.abs() < 1e-6, "level: {:?}", seen(&v));
                    assert_eq!(l.steering(), Steering::Compass);
                }
            }
        }
    }
}

#[test]
fn the_horizon_stays_level_when_the_phone_leans() {
    for screen in SCREENS {
        let mut l = LookAround::new();
        l.set_screen(screen);
        l.read(&reading(Phone::Android, held(30.0, 0.0, 20.0, screen), 0.0));
        let v = l.step(DT, &PLACE);
        // The picture leans against the phone by the same 20°.
        assert!((seen(&v).2.abs() - 20.0).abs() < 1e-6, "{:?}", seen(&v));
        assert!(off_deg(&v, 30.0, 0.0) < 1e-6);
        assert!(seen(&v).2 < 0.0, "leaning right lowers the right side");
    }
}

/// Runs a movement and gives the largest step of the view per frame and
/// the largest distance from the phone's direction.
fn run(phone: Phone, screen: f64, secs: f64, at: impl Fn(f64) -> (f64, f64)) -> (f64, f64) {
    let mut l = LookAround::new();
    l.set_screen(screen);
    let (mut step, mut behind) = (0.0f64, 0.0f64);
    let mut last: Option<DVec3> = None;
    let mut t = 0.0;
    while t < secs {
        let (az, el) = at(t);
        l.read(&reading(phone, held(az, el, 0.0, screen), 0.0));
        let v = l.step(DT, &PLACE);
        behind = behind.max(off_deg(&v, az, el));
        let look = DVec3::from(v.look);
        if let Some(p) = last {
            step = step.max(p.angle_between(look).to_degrees());
        }
        last = Some(look);
        t += DT;
    }
    (step, behind)
}

#[test]
fn a_full_turn_over_north_has_no_jump_and_hardly_lags() {
    for phone in PHONES {
        for screen in SCREENS {
            // 90° a second, twice over north: 1.5° a frame.
            let (step, behind) = run(phone, screen, 8.0, |t| (90.0 * t, 0.0));
            assert!(step < 1.7, "{phone:?} {screen}: {step}");
            assert!(behind < 3.0, "{phone:?} {screen}: {behind}");
        }
    }
}

#[test]
fn half_a_turn_in_half_a_second_is_followed() {
    let (_, behind) = run(Phone::Android, 0.0, 0.5, |t| (360.0 * t, 0.0));
    assert!(behind < 10.0, "28 ms behind at most: {behind}");
}

#[test]
fn from_the_feet_over_the_sky_without_a_flip() {
    for phone in PHONES {
        for screen in SCREENS {
            // From straight down to 80° past straight up, 45° a second.
            let mut l = LookAround::new();
            l.set_screen(screen);
            let mut last: Option<(DVec3, DVec3)> = None;
            let mut t = 0.0;
            while t < 5.7 {
                let el = -88.0 + 45.0 * t;
                let q = held(70.0, el, 0.0, screen);
                l.read(&reading(phone, q, 0.0));
                let v = l.step(DT, &PLACE);
                let (look, up) = (DVec3::from(v.look), DVec3::from(v.up));
                if let Some((a, b)) = last {
                    let turn = a.angle_between(look).max(b.angle_between(up));
                    assert!(turn.to_degrees() < 1.5, "{phone:?} {screen} {el}: {turn}");
                }
                last = Some((look, up));
                t += DT;
            }
        }
    }
}

/// A made-up noise series in −1 … 1 (no random numbers in tests).
fn noise(i: usize, k: usize) -> f64 {
    let x = ((i * 7919 + k * 104_729) as f64 * 12.9898).sin() * 43_758.545;
    (x - x.floor()) * 2.0 - 1.0
}

#[test]
fn held_still_it_does_not_tremble() {
    for phone in PHONES {
        let mut l = LookAround::new();
        let (mut lo, mut hi) = (f64::MAX, f64::MIN);
        for i in 0..600 {
            let q = held(200.0 + 0.3 * noise(i, 1), 5.0 + 0.3 * noise(i, 2), 0.0, 0.0);
            // The compass trembles far more.
            l.read(&reading(phone, q, 8.0 * noise(i, 3)));
            let v = l.step(DT, &PLACE);
            if i > 300 {
                let az = short_way_deg(seen(&v).0 - 200.0);
                (lo, hi) = (lo.min(az), hi.max(az));
            }
        }
        assert!(hi - lo < 0.6, "{phone:?}: {lo} … {hi}");
        assert!(lo > -2.0 && hi < 2.0, "{phone:?}: {lo} … {hi}");
    }
}

#[test]
fn a_short_disturbance_of_the_compass_does_not_turn_the_view() {
    let mut l = LookAround::new();
    let q = held(120.0, 0.0, 0.0, 0.0);
    let mut worst = 0.0f64;
    for i in 0..600 {
        // A tram for 1.5 s.
        let magnet = if (200..290).contains(&i) { 90.0 } else { 0.0 };
        l.read(&reading(Phone::IPhone(40.0), q, magnet));
        worst = worst.max(off_deg(&l.step(DT, &PLACE), 120.0, 0.0));
    }
    assert!(worst < 0.1, "{worst}");
    // One that stays was right after all.
    for _ in 0..600 {
        l.read(&reading(Phone::IPhone(40.0), q, 90.0));
        l.step(DT, &PLACE);
    }
    assert!(off_deg(&l.step(DT, &PLACE), 210.0, 0.0) < 3.0);
}

#[test]
fn turning_the_phone_on_its_side_keeps_the_direction() {
    // The phone turns, then the page reports the new screen.
    let mut l = LookAround::new();
    for i in 0..120 {
        let roll = -90.0 * (f64::from(i) / 60.0).min(1.0);
        l.read(&reading(
            Phone::IPhone(20.0),
            held(75.0, 0.0, roll, 0.0),
            0.0,
        ));
        l.step(DT, &PLACE);
    }
    l.set_screen(90.0);
    let v = l.step(DT, &PLACE);
    assert!(off_deg(&v, 75.0, 0.0) < 1.0, "{:?}", seen(&v));
    assert!(seen(&v).2.abs() < 1.0, "{:?}", seen(&v));
}

#[test]
fn the_finger_corrects_the_direction_and_it_can_be_taken_back() {
    let mut l = LookAround::new();
    let q = held(90.0, 10.0, 0.0, 0.0);
    l.read(&reading(Phone::Android, q, 0.0));
    l.step(DT, &PLACE);
    // A quarter of a 60° wide picture to the left: 15° to the right; a
    // drag up and down does nothing while the sensors steer.
    l.drag(-0.25, 0.3, (60.0, 90.0));
    let v = l.step(DT, &PLACE);
    assert!(off_deg(&v, 105.0, 10.0) < 1e-6, "{:?}", seen(&v));
    assert!((l.hand_deg() - 15.0).abs() < 1e-9);
    // It stays while the phone turns.
    for _ in 0..120 {
        l.read(&reading(Phone::Android, held(180.0, 0.0, 0.0, 0.0), 0.0));
        l.step(DT, &PLACE);
    }
    assert!(off_deg(&l.step(DT, &PLACE), 195.0, 0.0) < 0.1);
    l.reset_hand();
    assert!(off_deg(&l.step(DT, &PLACE), 180.0, 0.0) < 0.1);
}

#[test]
fn without_a_compass_it_starts_where_the_camera_looked() {
    let mut l = LookAround::new();
    let mut b = PLACE;
    b.start_deg = 300.0;
    let mut r = reading(Phone::IPhone(77.0), held(10.0, 0.0, 0.0, 0.0), 0.0);
    r.compass = None;
    l.read(&r);
    let v = l.step(DT, &b);
    assert_eq!(l.steering(), Steering::NoCompass);
    let grid = |v: &Look| v.look[0].atan2(-v.look[2]).to_degrees().rem_euclid(360.0);
    assert!((grid(&v) - 300.0).abs() < 1e-6, "{}", grid(&v));
    // From there it turns with the phone.
    let mut r = reading(Phone::IPhone(77.0), held(50.0, 0.0, 0.0, 0.0), 0.0);
    r.compass = None;
    for _ in 0..120 {
        l.read(&r);
        l.step(DT, &b);
    }
    let v = l.step(DT, &b);
    assert!((grid(&v) - 340.0).abs() < 0.1, "{}", grid(&v));
    // A heading marked invalid (accuracy below 0) is none.
    r.compass = Some(Compass {
        heading_deg: 5.0,
        accuracy_deg: -1.0,
    });
    l.read(&r);
    assert_eq!(l.steering(), Steering::NoCompass);
}

#[test]
fn without_sensors_the_finger_turns_it() {
    let mut l = LookAround::new();
    let mut b = PLACE;
    b.start_deg = 90.0;
    let v = l.step(DT, &b);
    assert_eq!(l.steering(), Steering::Finger);
    assert!((v.look[0] - 1.0).abs() < 1e-9, "{v:?}");
    // The ground follows the finger: dragged down, the view goes up.
    l.drag(0.5, 0.5, (60.0, 40.0));
    let v = l.step(DT, &b);
    let az = v.look[0].atan2(-v.look[2]).to_degrees();
    assert!((az - 60.0).abs() < 1e-9 && (v.look[1].asin().to_degrees() - 20.0).abs() < 1e-9);
    // Never over the top.
    l.drag(0.0, 20.0, (60.0, 40.0));
    let v = l.step(DT, &b);
    assert!(v.up[1] > 0.0 && v.look[1] < 0.9999);
}

#[test]
fn a_poor_compass_is_said_briefly_and_not_all_the_time() {
    let mut l = LookAround::new();
    let mut r = reading(Phone::IPhone(0.0), held(0.0, 0.0, 0.0, 0.0), 0.0);
    r.compass = Some(Compass {
        heading_deg: 0.0,
        accuracy_deg: 45.0,
    });
    let mut shown = 0;
    for _ in 0..(30 * 60) {
        l.read(&r);
        l.step(DT, &PLACE);
        shown += usize::from(l.poor_compass_hint());
    }
    assert!((340..=370).contains(&shown), "about 6 s in 30: {shown}");
    // Better again: gone at once, and never shown for a good one.
    r.compass = Some(Compass {
        heading_deg: 0.0,
        accuracy_deg: 10.0,
    });
    l.read(&r);
    l.step(DT, &PLACE);
    assert!(!l.poor_compass_hint());
}

#[test]
fn readings_with_holes_are_left_out() {
    let mut l = LookAround::new();
    l.read(&Reading {
        alpha: f64::NAN,
        beta: 0.0,
        gamma: 0.0,
        absolute: true,
        compass: None,
    });
    assert_eq!(l.steering(), Steering::Finger);
    assert!(l.step(DT, &PLACE).look.iter().all(|v| v.is_finite()));
    // Once absolute, a relative reading beside it does not take over.
    l.read(&reading(Phone::Android, held(40.0, 0.0, 0.0, 0.0), 0.0));
    let mut r = reading(Phone::IPhone(90.0), held(200.0, 0.0, 0.0, 0.0), 0.0);
    r.compass = None;
    l.read(&r);
    assert!(off_deg(&l.step(DT, &PLACE), 40.0, 0.0) < 1e-6);
}
