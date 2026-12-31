use super::*;
use ocw_world::geo::{UtmFrame, UtmZone};
use ocw_worldstore::world_list::{ListedKind, ListedRoute};

/// The town hall square of Vaduz.
const LAT: f64 = 47.1410;
const LON: f64 = 9.5215;

fn fix(east_m: f64, accuracy_m: f64) -> Fix {
    let m = 111_195.0 * LAT.to_radians().cos();
    Fix::read(LAT, LON + east_m / m, accuracy_m).unwrap()
}

/// The icon tapped and a first good reading taken.
fn looking() -> Here {
    let mut h = Here::default();
    assert_eq!(h.event(Event::Started, 0.0), None);
    assert_eq!(h.light(), Light::Searching);
    h.event(Event::Fix(fix(0.0, 12.0)), 1.0);
    assert!(matches!(h.tick(1.0, 0.02), Some(Act::Look(_))));
    h
}

fn on_the_map() -> Here {
    let mut h = looking();
    let go = h.found(Found::Built { road_m: 42.0 }, &RideNow::default(), 1.0);
    assert!(matches!(go, Some(Act::Go { reload: true, .. })));
    h
}

#[test]
fn nothing_prints_the_place() {
    let mut h = on_the_map();
    h.tick(1.1, 0.1);
    let all = [
        format!("{h:?}"),
        h.json(),
        format!("{:?}", h.marker()),
        format!("{:?}", Event::Fix(fix(0.0, 5.0))),
        format!("{:?}", Act::Look(fix(0.0, 5.0))),
        format!("{:?}", looking()),
    ]
    .join("\n");
    for part in ["47.1", "9.52", "9.5215"] {
        assert!(!all.contains(part), "{part} in {all}");
    }
}

#[test]
fn a_tap_searches_shows_and_the_next_forgets() {
    let mut h = Here::default();
    assert_eq!(h.light(), Light::Off);
    // No tap: a reading means nothing.
    h.event(Event::Fix(fix(0.0, 5.0)), 0.0);
    assert!(h.tick(0.1, 0.1).is_none() && h.marker().is_none());
    let mut h = on_the_map();
    assert_eq!(h.light(), Light::On);
    assert!(h.marker().is_some());
    assert!(h.note().unwrap().contains("40 m away"), "{:?}", h.note());
    h.event(Event::Stopped, 5.0);
    assert_eq!(h.light(), Light::Off);
    assert!(h.marker().is_none() && h.track.is_none() && h.note().is_none());
}

#[test]
fn a_coarse_first_reading_waits_for_a_better_one() {
    let mut h = Here::default();
    h.event(Event::Started, 0.0);
    h.event(Event::Fix(fix(900.0, 1500.0)), 0.5);
    assert!(h.tick(1.0, 0.02).is_none(), "a better one may come");
    h.event(Event::Fix(fix(0.0, 20.0)), 2.0);
    assert_eq!(h.tick(2.0, 0.02), Some(Act::Look(fix(0.0, 20.0))));
    // None better: the coarse one, and the rider is told how coarse.
    let mut h = Here::default();
    h.event(Event::Started, 0.0);
    h.event(Event::Fix(fix(0.0, 3000.0)), 0.5);
    assert!(matches!(h.tick(BETTER_S, 0.02), Some(Act::Look(_))));
    h.found(Found::Built { road_m: 10.0 }, &RideNow::default(), 7.0);
    let said = h.note().unwrap();
    assert!(said.contains("only to about 3.0 km"), "{said}");
    assert_eq!(h.marker().unwrap().accuracy_m, 3000.0);
}

#[test]
fn refusals_say_what_to_do() {
    for (why, device, part) in [
        (Refusal::Denied, Device::Iphone, "Safari Websites"),
        (Refusal::Denied, Device::Android, "Permissions"),
        (Refusal::Denied, Device::Other, "beside the address"),
        (Refusal::NoFix, Device::Iphone, "found no location"),
        (Refusal::Insecure, Device::Other, "https"),
    ] {
        let mut h = Here::for_device(device);
        h.event(Event::Started, 0.0);
        let act = (h.event(Event::Failed(why), 1.0)).or_else(|| h.tick(BETTER_S, 0.02));
        assert_eq!(act, Some(Act::Stop));
        assert_eq!(h.light(), Light::Refused);
        assert!(h.note().unwrap().contains(part), "{:?}", h.note());
        // The words go, the icon stays.
        h.tick(BETTER_S + NOTE_S, 0.02);
        assert!(h.note().is_none() && h.light() == Light::Refused);
    }
    // "Nothing found" at first, a place a moment later: a phone indoors.
    let mut h = Here::default();
    h.event(Event::Started, 0.0);
    h.event(Event::Failed(Refusal::NoFix), 0.1);
    assert!(h.tick(1.0, 0.02).is_none() && h.light() == Light::Searching);
    h.event(Event::Fix(fix(0.0, 30.0)), 2.0);
    assert!(matches!(h.tick(2.0, 0.02), Some(Act::Look(_))));
    // Nothing at all from the device.
    let mut h = Here::default();
    h.event(Event::Started, 0.0);
    assert!(h.tick(SEARCH_S - 0.1, 0.02).is_none());
    assert_eq!(h.tick(SEARCH_S, 0.02), Some(Act::Stop));
    assert_eq!(h.light(), Light::Refused);
}

#[test]
fn a_gap_in_the_readings_keeps_the_marker_a_taken_back_permission_does_not() {
    let mut h = on_the_map();
    assert_eq!(h.event(Event::Failed(Refusal::NoFix), 30.0), None);
    assert!(h.marker().is_some());
    assert_eq!(
        h.event(Event::Failed(Refusal::Denied), 31.0),
        Some(Act::Stop)
    );
    assert!(h.marker().is_none());
}

#[test]
fn whatever_would_be_lost_is_asked_first() {
    let shared = RideNow {
        shared: true,
        ..RideNow::default()
    };
    for (ride, part) in [
        (shared, "leave the ride with the others"),
        (
            RideNow {
                race: true,
                ..RideNow::default()
            },
            "race ends",
        ),
        (
            RideNow {
                workout: true,
                ..RideNow::default()
            },
            "workout ends",
        ),
        (
            RideNow {
                ridden_m: 2500.0,
                ..RideNow::default()
            },
            "is saved",
        ),
    ] {
        for found in [
            Found::Built { road_m: 42.0 },
            Found::Loaded {
                rider_m: 900.0,
                road_m: 42.0,
            },
        ] {
            let loaded = matches!(found, Found::Loaded { .. });
            let mut h = looking();
            assert_eq!(h.found(found.clone(), &ride, 1.0), None, "{part}");
            assert!(h.question().unwrap().text.contains(part));
            // No: nothing moves; the marker stays where it can be seen.
            let mut no = h.clone();
            let act = no.event(Event::Answer(false), 2.0);
            assert_eq!(act, (!loaded).then_some(Act::Stop));
            assert_eq!(no.marker().is_some(), loaded);
            assert!(no.question().is_none());
            // Yes: there; out of a shared ride never within its session.
            let Some(Act::Go { reload, to }) = h.answer(true) else {
                panic!("{part}: no go");
            };
            assert!(to.own);
            assert_eq!(reload, !loaded || ride.shared || ride.race);
            assert_eq!(h.answer(true), None, "answered once");
        }
    }
    // The first metres are nothing to ask about.
    let first = RideNow {
        ridden_m: 40.0,
        ..RideNow::default()
    };
    assert!(first.costs().is_empty());
}

#[test]
fn there_already_moves_nobody() {
    let mut h = looking();
    let shared = RideNow {
        shared: true,
        ..RideNow::default()
    };
    let there = Found::Loaded {
        rider_m: 20.0,
        road_m: 15.0,
    };
    assert_eq!(h.found(there, &shared, 1.0), None);
    assert!(h.question().is_none() && h.marker().is_some());
}

#[test]
fn a_place_off_the_map_offers_the_nearest_region() {
    let mut h = looking();
    let to = Target {
        lat: 42.5,
        lon: 1.5,
        own: false,
    };
    let near = Nearest {
        name: Some("Andorra".into()),
        distance_m: 41_000.0,
        to: to.clone(),
    };
    let act = h.found(Found::Outside(Some(near)), &RideNow::default(), 1.0);
    assert_eq!(act, Some(Act::Stop), "the place is not needed any more");
    assert!(h.track.is_none() && h.light() == Light::Off);
    let q = h.question().unwrap().clone();
    assert_eq!(q.yes, "Ride in Andorra");
    assert!(q.text.contains("about 41 km away"), "{}", q.text);
    assert_eq!(h.answer(true), Some(Act::Go { to, reload: true }));
    // No region at all, no list.
    for f in [Found::Outside(None), Found::NoList] {
        let mut h = looking();
        assert_eq!(h.found(f, &RideNow::default(), 1.0), Some(Act::Stop));
        assert!(h.note().is_some() && h.question().is_none());
        assert_eq!(h.light(), Light::Off);
    }
}

#[test]
fn no_road_near_says_so_and_moves_nobody() {
    for drawn in [false, true] {
        let mut h = looking();
        let act = h.found(Found::NoRoad { drawn }, &RideNow::default(), 1.0);
        assert_eq!(act, (!drawn).then_some(Act::Stop));
        assert!(h.note().unwrap().contains("within 3 km"), "{:?}", h.note());
        assert_eq!(h.marker().is_some(), drawn);
    }
}

#[test]
fn the_marker_follows_and_does_not_jump_on_a_poor_reading() {
    let start = fix(0.0, 10.0);
    let mut t = Track::new(start, 0.0);
    // Noise of the size the device admits moves it less than the noise.
    for i in 1..=20 {
        t.feed(fix(if i % 2 == 0 { 8.0 } else { -8.0 }, 10.0), f64::from(i));
        t.step(1.0);
        assert!(t.shown().distance_m(&start) < 8.0, "{i}");
    }
    // A poor one is left out.
    assert!(!t.feed(fix(700.0, 900.0), 21.0));
    // A walk is followed.
    for i in 0..60 {
        let at = fix(1.4 * f64::from(i), 8.0);
        t.feed(at, 22.0 + f64::from(i));
        t.step(1.0);
    }
    assert!(t.shown().distance_m(&fix(1.4 * 59.0, 8.0)) < 8.0);
    // A train's jump is taken, and the marker glides there.
    t.feed(fix(2000.0, 10.0), 90.0);
    t.step(0.02);
    assert!(t.shown().distance_m(&fix(2000.0, 10.0)) > 1500.0);
    for _ in 0..200 {
        t.step(0.02);
    }
    assert!(t.shown().distance_m(&fix(2000.0, 10.0)) < 5.0);
    // The circle never claims more than the device.
    let mut t = Track::new(fix(0.0, 10.0), 0.0);
    for i in 1..=50 {
        t.feed(fix(0.0, 25.0), f64::from(i));
    }
    assert!(t.at().accuracy_m >= 25.0);
    // Only poor ones for a minute: then they count.
    assert!(t.feed(fix(0.0, 900.0), 50.0 + KEEP_GOOD_S));
    assert_eq!(t.at().accuracy_m, 900.0);
}

#[test]
fn bad_readings_are_none() {
    assert!(Fix::read(f64::NAN, 0.0, 5.0).is_none());
    assert!(Fix::read(91.0, 0.0, 5.0).is_none());
    assert_eq!(Fix::read(1.0, 1.0, f64::NAN).unwrap().accuracy_m, POOR_M);
}

#[test]
fn distances_claim_no_more_than_they_know() {
    for (m, text) in [
        (2.0, "5 m"),
        (42.0, "40 m"),
        (430.0, "450 m"),
        (999.0, "1.0 km"),
        (41_300.0, "41 km"),
    ] {
        assert_eq!(about_text(Units::Metric, m), text);
    }
}

fn earth(routes: Vec<ListedRoute>) -> ListedWorld {
    let zone = UtmZone::parse("32N").unwrap();
    ListedWorld {
        title: "Earth".into(),
        kind: ListedKind::Earth {
            version: "1".into(),
            zone: "32N".into(),
        },
        spec: "https://files.invalid/worlds/earth/versions/1.json".into(),
        bytes: 0,
        area_km2: None,
        routes,
        area: Some(ListedArea::Blocks {
            frame: UtmFrame {
                zone,
                easting0: 536_000.0,
                northing0: 5_216_000.0,
            },
            blocks: vec![[536, 5216, 8], [544, 5216, 8]],
        }),
        names: Vec::new(),
    }
}

#[test]
fn the_nearest_land_is_found_by_its_blocks() {
    // Zurich main station: about 70 km west of the made-up blocks.
    let (lat, lon) = (47.3779, 8.5403);
    let n = nearest_built(&[earth(Vec::new())], None, lat, lon).unwrap();
    assert!((60_000.0..85_000.0).contains(&n.distance_m), "{n:?}");
    assert!((n.to.lat - 47.13).abs() < 0.05 && (n.to.lon - 9.53).abs() < 0.05);
    assert!(!n.to.own && n.name.is_none());
    // A route's start there is the better place to begin.
    let route = |start| ListedRoute {
        name: "Ada's loop".into(),
        start: Some(start),
        ..ListedRoute::default()
    };
    let w = earth(vec![route((42.0, 1.5)), route((47.14, 9.52))]);
    let n = nearest_built(&[w], None, lat, lon).unwrap();
    assert_eq!((n.to.lat, n.to.lon), (47.14, 9.52));
    assert!(nearest_built(&[], None, lat, lon).is_none());
}

#[test]
fn the_nearest_land_has_a_name() {
    let index = crate::region_selection::bundled_index().unwrap();
    let n = nearest_built(&[earth(Vec::new())], Some(&index), 47.3779, 8.5403).unwrap();
    assert_eq!(n.name.as_deref(), Some("Liechtenstein"));
}

/// The marker is ahead of the rider at the start: 35 m along the road that
/// leads there, over its pieces, and never off the graph.
#[test]
fn the_ride_starts_a_little_before_the_place() {
    use ocw_worldstore::stream::made_up;
    // Each 20 m span bends 3 m to one side halfway through. Measure
    // along the road from the projected point, not the easting of the fix.
    let net = made_up::network(20.0, 1);
    for x in [1_510.0, 3_007.0] {
        let fix = [x, made_up::ROAD_Z + 4.0];
        let (edge, offset, _) = net.start_near(fix).unwrap();
        let nearest = net.geometry(edge).point_at(offset);
        let (e, s, forward) = run_up(&net, fix).unwrap();
        let p = net.geometry(e).point_at(s);
        assert!(forward && net.edge(e).oneway.allows(true));
        let along = (nearest[0] - p[0]) * 10.0_f64.hypot(3.0) / 10.0;
        assert!((along - RUN_UP_M).abs() < 1e-6, "{along} before {x}");
    }
    // At the road's very start there is no way before it.
    let (e, s, _) = run_up(&net, [-500.0, made_up::ROAD_Z]).unwrap();
    assert!(s <= 1.0, "{e} {s}");
}
