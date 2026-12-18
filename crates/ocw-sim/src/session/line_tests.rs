//! The riding line in the session (spec 5.2.1 *Riding line*, decided
//! 2026-11-28): bots and autodrive ride the middle of the lane on the
//! driving side of two-lane roads, a bit right of centre on narrow and
//! single-lane one-way roads, the right half of two-way cycle paths, the
//! kerb lane of wide roads; mirrored in left-hand traffic; smooth across
//! changes of the road; the start formation and the group on their side;
//! overtaking on the left and back; the prediction rides the same line.

use super::*;
use crate::prediction::Predictor;
use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};

/// A straight chain along +x, 300 m per edge: a 7 m two-lane road, a 4 m
/// lane, a 7 m one-way, a 4 m two-way cycle path, a 14 m four-lane road.
fn chain(keep_left: bool) -> Arc<RoadNetwork> {
    let roads = [
        (RoadClass::Secondary, 7.0, Oneway::No),
        (RoadClass::Unclassified, 4.0, Oneway::No),
        (RoadClass::Tertiary, 7.0, Oneway::Forward),
        (RoadClass::Cycleway, 4.0, Oneway::No),
        (RoadClass::Primary, 14.0, Oneway::No),
    ];
    let vertices: Vec<[f64; 2]> = (0..=roads.len()).map(|i| [i as f64 * 300.0, 0.0]).collect();
    let edges = roads
        .iter()
        .enumerate()
        .map(|(i, &(class, width_m, oneway))| Edge {
            id: EdgeId(900 + i as u64),
            from: VertexId(i as u32),
            to: VertexId(i as u32 + 1),
            points: vec![vertices[i], vertices[i + 1]],
            class,
            name: None,
            width_m,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway,
            bike: Default::default(),
            osm_way: i as i64,
            profile: Vec::new(),
        })
        .collect();
    let mut net = RoadNetwork::new(RoadGraph {
        vertices,
        edges,
        boundary_vertices: Default::default(),
    });
    net.keep_left = keep_left;
    Arc::new(net)
}

/// The expected line in the middle of each edge of [`chain`].
const CHAIN_LINES: [f64; 5] = [1.75, 0.6, 1.75, 1.0, 5.25];

fn chain_ride(keep_left: bool) -> Session {
    Session::free_ride(
        chain(keep_left),
        FreeRideStart {
            edge: 0,
            offset_m: 20.0,
            forward: true,
        },
    )
}

/// Rides a bot along the chain: (edge, metres along it, lateral, heading)
/// every tick, until it is 1,450 m along.
fn ride_chain(keep_left: bool) -> Vec<(usize, f64, f64, f64)> {
    let mut s = chain_ride(keep_left);
    let id = s.add_bot("Ada Rider", 260.0);
    s.set_bot_power(id, 260.0, true);
    let mut out = Vec::new();
    for _ in 0..(400.0 / SIM_DT) as u32 {
        s.step();
        let st = s.rider_state(id).unwrap();
        let Some((e, _, along)) = s.path(id).unwrap().locate(st.distance) else {
            continue;
        };
        out.push((e, along, st.lateral_offset, st.heading));
        if e == 4 && along > 150.0 {
            break;
        }
        assert!(!s.riders[&id].scraping, "scraped at edge {e} {along:.0} m");
    }
    out
}

#[test]
fn bots_ride_the_line_of_each_kind_of_road() {
    let rows = ride_chain(false);
    for (e, want) in CHAIN_LINES.iter().enumerate() {
        let at: Vec<f64> = rows
            .iter()
            .filter(|r| r.0 == e && (r.1 - 150.0).abs() < 5.0)
            .map(|r| r.2)
            .collect();
        assert!(!at.is_empty(), "edge {e} ridden");
        for l in at {
            assert!((l - want).abs() < 0.05, "edge {e}: {l:.3}, want {want}");
        }
    }
}

#[test]
fn left_hand_traffic_mirrors_the_line() {
    let rows = ride_chain(true);
    for (e, want) in CHAIN_LINES.iter().enumerate() {
        for r in rows
            .iter()
            .filter(|r| r.0 == e && (r.1 - 150.0).abs() < 5.0)
        {
            assert!(
                (r.2 + want).abs() < 0.05,
                "edge {e}: {:.3}, want {}",
                r.2,
                -want
            );
        }
    }
}

#[test]
fn the_line_changes_smoothly_between_roads() {
    let rows = ride_chain(false);
    // Each tick moves the rider at most a few cm sideways, also where the
    // road narrows from 7 m to 4 m and widens again; the angle to the road
    // stays small (a gentle lane change, no swerve).
    for w in rows.windows(2) {
        assert!((w[1].2 - w[0].2).abs() < 0.04, "{:?} → {:?}", w[0], w[1]);
    }
    // (After the start: the bot leaves its formation place first.)
    let first_three = rows.iter().filter(|r| r.0 <= 2 && (r.0 > 0 || r.1 > 120.0));
    let steepest = first_three.map(|r| r.3.abs()).fold(0.0, f64::max);
    assert!(
        steepest < 0.15,
        "steepest angle to the road {steepest:.3} rad"
    );
    // The change takes some metres of road, not one tick.
    let leaving: Vec<&(usize, f64, f64, f64)> = rows
        .iter()
        .filter(|r| (r.0 == 0 && r.1 > 250.0) || (r.0 == 1 && r.1 < 60.0))
        .collect();
    let started = leaving.iter().position(|r| r.2 < 1.7).expect("moves in");
    let done = leaving.iter().position(|r| r.2 < 0.65).expect("settles");
    let ticks = done - started;
    assert!(
        f64::from(ticks as u32) * SIM_DT * 9.0 > 10.0,
        "{ticks} ticks"
    );
}

/// A flat loop of about 2 km, 7 m wide (a two-lane road).
fn oval() -> Route {
    let mut pts = Vec::new();
    for i in 0..200 {
        let t = f64::from(i) / 200.0 * std::f64::consts::TAU;
        pts.push([500.0 * t.cos(), 0.0, 200.0 * t.sin()]);
    }
    Route::from_points("oval", "Oval", pts, true, 7.0).expect("oval")
}

#[test]
fn the_start_formation_stands_on_the_driving_side() {
    let mut s = Session::new(oval());
    let me = s.add_rider("Ada Rider", RiderProfile::default());
    let bots: Vec<RiderId> = (0..5)
        .map(|k| s.add_bot(format!("Bea Climber {k}"), 200.0))
        .collect();
    let limit = physics::lateral_limit(7.0);
    let line = ride::line(s.track(me), s.rider_state(me).unwrap().distance);
    assert!((line - 1.75).abs() < 1e-9);
    // The client in the front row's centre: on the line.
    assert!((s.rider_state(me).unwrap().lateral_offset - (line - 0.35)).abs() < 1e-9);
    for id in std::iter::once(me).chain(bots) {
        let l = s.rider_state(id).unwrap().lateral_offset;
        assert!(l > 0.0, "{id:?} left of the centre: {l}");
        assert!(l <= limit - 0.3 + 1e-9, "{id:?} in the edge zone: {l}");
    }
    // Riding off, nobody moves to the other side.
    for _ in 0..(20.0 / SIM_DT) as u32 {
        s.step();
    }
    for (id, r) in &s.riders {
        assert!(r.state.lateral_offset > 0.0, "{id:?}: {:?}", r.state);
    }
}

/// Puts a bot at `distance` on the line, riding at `speed` with `watts`.
fn put_on_line(s: &mut Session, id: RiderId, distance: f64, speed: f64, watts: f64) {
    s.set_bot_power(id, watts, true);
    let line = ride::line(s.track(id), distance);
    let r = s.riders.get_mut(&id).unwrap();
    r.state = RiderState {
        distance,
        speed,
        lateral_offset: line,
        ..Default::default()
    };
    r.line_m = line;
    r.steering = Steering::Auto(0.0);
    r.avoid = Default::default();
}

#[test]
fn overtaking_passes_on_the_left_and_comes_back_to_the_line() {
    for keep_left in [false, true] {
        let net = chain(keep_left);
        let mut s = Session::free_ride(
            net,
            FreeRideStart {
                edge: 0,
                offset_m: 5.0,
                forward: true,
            },
        );
        s.set_collisions(true);
        let slow = s.add_bot("Cy Slow", 90.0);
        let fast = s.add_bot("Di Fast", 400.0);
        put_on_line(&mut s, slow, 60.0, 5.0, 90.0);
        put_on_line(&mut s, fast, 20.0, 10.0, 400.0);
        let side = if keep_left { -1.0 } else { 1.0 };
        let mut widest: f64 = 0.0;
        let mut passed_at = None;
        let mut first_contact = None;
        for t in 0..(60.0 / SIM_DT) as u32 {
            if passed_at.is_some_and(|p| t > p + (8.0 / SIM_DT) as u32) {
                break;
            }
            s.step();
            let (a, b) = (s.rider_state(fast).unwrap(), s.rider_state(slow).unwrap());
            if first_contact.is_none() && s.collision_stats().contacts > 0 {
                first_contact = Some((t, a, b));
            }
            if (a.distance - b.distance).abs() < 2.0 {
                // Beside: the passer is on the overtaking side (left in
                // right-hand traffic), still on its own half of the road.
                let gap = side * (b.lateral_offset - a.lateral_offset);
                widest = widest.max(gap);
                assert!(side * a.lateral_offset > -0.3, "{keep_left}: {a:?}");
            }
            if passed_at.is_none() && a.distance > b.distance + 25.0 {
                passed_at = Some(t);
            }
        }
        assert!(passed_at.is_some(), "{keep_left}: passed");
        assert!(widest > 0.8, "{keep_left}: passed {widest:.2} m beside");
        // Back on the line once past (still on the two-lane road).
        let a = s.rider_state(fast).unwrap();
        let (e, _, _) = s.path(fast).unwrap().locate(a.distance).unwrap();
        assert_eq!(e, 0);
        assert!(
            (a.lateral_offset - side * 1.75).abs() < 0.1,
            "{keep_left}: {a:?}"
        );
        assert_eq!(first_contact, None, "{keep_left}");
    }
}

#[test]
fn a_mixed_group_rides_on_its_side() {
    let mut s = Session::new(oval());
    s.set_collisions(true);
    let ids: Vec<RiderId> = (0..8)
        .map(|k| {
            let w = 120.0 + 40.0 * f64::from(k);
            let id = s.add_bot(format!("Eve Group {k}"), w);
            s.set_bot_power(id, w, true);
            id
        })
        .collect();
    let (mut samples, mut left_of_centre, mut lowest) = (0u32, 0u32, f64::MAX);
    for t in 0..(8.0 * 60.0 / SIM_DT) as u32 {
        s.step();
        if t % 50 != 0 {
            continue;
        }
        for id in &ids {
            let l = s.rider_state(*id).unwrap().lateral_offset;
            samples += 1;
            lowest = lowest.min(l);
            if l < 0.0 {
                left_of_centre += 1;
            }
        }
    }
    // The field mixes (the strong pass the weak on the left), yet it stays
    // on the right half: passes on the inside of the lane, nobody on the
    // far side's line.
    let share = f64::from(left_of_centre) / f64::from(samples);
    eprintln!("left of the centre {share:.3} of the time, lowest {lowest:.2} m");
    assert!(share < 0.05, "{share:.3} of the time left of the centre");
    assert!(lowest > -1.2, "lowest {lowest:.2}");
    assert_eq!(s.collision_stats().contacts, 0);
    // The field mixed: the strongest, from the last row, ends far ahead of
    // everyone (it passed them all).
    let d = |k: usize| s.rider_state(ids[k]).unwrap().distance;
    assert!(d(7) > d(0) + 1500.0, "{} {}", d(7), d(0));
    assert!((0..7).all(|k| d(7) > d(k)));
    // Most ride the line itself (the middle of the right lane).
    let on_line = ids
        .iter()
        .filter(|id| (s.rider_state(**id).unwrap().lateral_offset - 1.75).abs() < 0.3)
        .count();
    assert!(on_line >= 5, "{on_line} of 8 on the line");
}

#[test]
fn the_prediction_rides_the_servers_line() {
    let mut s = chain_ride(false);
    let me = s.add_rider("Ada Rider", RiderProfile::default());
    let input = RiderInput {
        power_w: 280.0,
        ..Default::default()
    };
    s.apply_input(me, 1, input);
    // The line moved half a metre to the left of the riding line.
    s.set_lateral_target(me, 1, -0.5);
    let mut p = Predictor::new(RiderProfile::default(), s.rider_state(me).unwrap());
    p.set_lateral_target(-0.5);
    let mut worst: f64 = 0.0;
    for _ in 0..(110.0 / SIM_DT) as u32 {
        let path = s.path(me).unwrap().clone();
        s.step();
        p.step(&path, 280.0);
        let (a, b) = (s.rider_state(me).unwrap(), p.state());
        worst = worst.max((a.lateral_offset - b.lateral_offset).abs());
        worst = worst.max((a.distance - b.distance).abs());
    }
    let st = s.rider_state(me).unwrap();
    let (e, _, _) = s.path(me).unwrap().locate(st.distance).unwrap();
    assert!(e >= 2, "rode over the changes of road: edge {e}");
    assert!(worst < 1e-6, "server and prediction apart by {worst}");
}
