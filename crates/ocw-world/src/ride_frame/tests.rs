//! The zone seam at 12 E (32N / 33N) and the ride frame's rebase (spec
//! 4.7.5 W1, stage E3).

use std::sync::Arc;

use super::made_up::*;
use super::*;
use crate::geo::ellipsoid_distance_m;
use crate::network::RoadNetwork;
use crate::path::{RidePath, TurnReason};
use crate::track::Track;
fn close(a: [f64; 2], b: [f64; 2], tol: f64) -> bool {
    (a[0] - b[0]).hypot(a[1] - b[1]) < tol
}

#[test]
fn frames_compose_and_turn() {
    let a = Frame {
        scale_x: 1.0,
        rotation: 0.077,
        offset: [1234.0, -567.0],
    };
    let b = Frame {
        scale_x: 1.0,
        rotation: -0.031,
        offset: [-89_000.0, 4_000.0],
    };
    let ab = a.then(&b);
    for p in [[0.0, 0.0], [5000.0, -2000.0], [-12_345.6, 7_890.1]] {
        assert!(close(ab.apply(p), b.apply(a.apply(p)), 1e-6));
    }
    // A frame followed by its inverse is the identity.
    let id = a.then(&a.inverse());
    assert!(id.rotation.abs() < 1e-12 && close(id.offset, [0.0, 0.0], 1e-9));
    // Directions turn like differences of points.
    let (p, q) = ([10.0, 20.0], [13.0, 24.0]);
    let d = a.turn([3.0, 4.0]);
    let (mp, mq) = (a.apply(p), a.apply(q));
    assert!(close(d, [mq[0] - mp[0], mq[1] - mp[1]], 1e-9));
}

/// Spec 4.7.5 W1: the rebase moves the whole set by one rigid map into the
/// new zone's own metres – the east member gets the identity, its roads
/// and tiles are where its own package has them, lengths and indices stay.
#[test]
fn the_rebase_puts_the_set_into_the_new_zones_own_metres() {
    let mut set = seam_world();
    let before = set.clone();
    let g0 = before.graph().unwrap().clone();
    assert_eq!(set.frame_member(), 0);
    assert!(set.rebase(0).is_none(), "already in the home's metres");
    let f = set.rebase(1).expect("rebased");
    let deg = f.rotation.to_degrees();
    assert!((deg.abs() - 4.42).abs() < 0.05, "{deg}");
    assert_eq!(set.frame_member(), 1);
    assert_eq!(set.projection(), east_proj());
    let m = set.members();
    assert!(m[1].frame.rotation.abs() < 1e-12 && m[1].frame.offset == [0.0, 0.0]);
    // The home member's frame is the old east frame's inverse.
    let inv = before.members()[1].frame.inverse();
    assert!((m[0].frame.rotation - inv.rotation).abs() < 1e-12);
    assert!(close(m[0].frame.offset, inv.offset, 1e-6));
    // The joined graph moved rigidly: same vertices and edges, every point
    // mapped, every length kept.
    let g1 = set.graph().unwrap();
    assert_eq!(g1.vertices.len(), g0.vertices.len());
    assert_eq!(g1.edges.len(), g0.edges.len());
    for (a, b) in g0.vertices.iter().zip(&g1.vertices) {
        assert!(close(f.apply(*a), *b, 1e-6));
    }
    for (a, b) in g0.edges.iter().zip(&g1.edges) {
        assert_eq!(a.id, b.id);
        assert!((a.length_m() - b.length_m()).abs() < 1e-6);
    }
    // The east roads are in 33N's own metres again (to rounding): each
    // vertex east of the seam where 33N projects its latitude / longitude.
    let frames = ZoneFrames::of(&set);
    let mut east = 0;
    for v in &g1.vertices {
        let (lat, lon) = frames.geo(*v);
        if lon > SEAM + 1e-6 {
            east += 1;
            assert!(close(*v, east_proj().project(lat, lon), 1e-6), "{v:?}");
        }
    }
    assert_eq!(east, 8);
    // The tiles' boxes follow: the east member's are its own keys'.
    let (lo, hi) = m[1].tile_bounds();
    assert!(lo[0] < hi[0] && lo[1] < hi[1]);
    assert!(set.generation() > before.generation());
    // Back again: the home's own metres, the graph where it started.
    let back = set.rebase(0).expect("rebased back");
    assert!(close(back.then(&f).offset, [0.0, 0.0], 1e-6));
    for (a, b) in g0.vertices.iter().zip(&set.graph().unwrap().vertices) {
        assert!(close(*a, *b, 1e-6));
    }
    assert_eq!(set.projection(), west_proj());
}

/// The set's points turn into latitude / longitude by the zone they lie in
/// (spec 4.7.5 W1): 100 km into 33N the start zone's projection alone is
/// tens of metres off, the zone's own is exact.
#[test]
fn points_turn_into_latlon_by_their_zone() {
    let set = seam_world();
    let frames = ZoneFrames::of(&set);
    for east_m in [-6000.0, -500.0, 0.0, 500.0, 6000.0, 50_000.0, 100_000.0] {
        let (lat, lon) = (LAT + 0.01, lon_at(east_m));
        let p = frames.project(lat, lon);
        let (la, lo) = frames.geo(p);
        let err = ellipsoid_distance_m((lat, lon), (la, lo));
        // In the 2 km band either zone may take the point: the frame
        // between them is good to centimetres there (spec 4.7.4 S-3a).
        let tol = if east_m.abs() <= 2000.0 { 0.05 } else { 1e-4 };
        assert!(err < tol, "{east_m}: {err} m");
        let home_only = west_proj().unproject(p);
        let off = ellipsoid_distance_m((lat, lon), home_only);
        if east_m >= 50_000.0 {
            eprintln!(
                "{} km into 33N: the 32N projection alone is {off:.1} m off",
                east_m / 1000.0
            );
            assert!(off > 10.0, "{east_m}: {off}");
        }
    }
    // A single projection: the projection itself.
    let one = ZoneFrames::single(west_proj());
    let p = [1234.0, -5678.0];
    assert_eq!(one.geo(p), west_proj().unproject(p));
    assert!(one.rebase_target(p).is_none());
}

/// The 2 km rule (spec 4.7.5 W1): the frame moves to the new zone only
/// more than 2 km past the seam, and back only 2 km inside the old one –
/// the band between is the hysteresis.
#[test]
fn the_frame_rebases_two_km_past_the_seam_and_back() {
    let mut set = seam_world();
    let mut frame = RideFrame::default();
    let at = |set: &WorldSet, east_m: f64| ZoneFrames::of(set).project(LAT, lon_at(east_m));
    for east_m in [-3000.0, -100.0, 100.0, 1000.0, 1990.0] {
        let p = at(&set, east_m);
        assert!(frame.follow(&mut set, p).is_none(), "{east_m}");
    }
    let p = at(&set, 2100.0);
    let f = frame.follow(&mut set, p).expect("2.1 km past the seam");
    assert_eq!((frame.member, frame.rebases), (1, 1));
    assert!(!frame.is_session());
    // The rider's point is the same place on the globe in the new metres.
    let q = at(&set, 2100.0);
    assert!(close(f.apply(p), q, 1e-6), "{:?} {q:?}", f.apply(p));
    // Riding back west: nothing until 2 km inside 32N.
    for east_m in [3000.0, 1000.0, -100.0, -1990.0] {
        let p = at(&set, east_m);
        assert!(frame.follow(&mut set, p).is_none(), "back {east_m}");
    }
    let p = at(&set, -2100.0);
    assert!(frame.follow(&mut set, p).is_some());
    assert_eq!((frame.member, frame.rebases), (0, 2));
    assert!(frame.from_session.rotation.abs() < 1e-12);
    assert!(close(frame.from_session.offset, [0.0, 0.0], 1e-6));
}

/// A ride east across 12 E (spec 4.7.5 E3): no U-turn at the seam, the
/// frame rebases once 2 km past it, and the rider's place does not jump –
/// before and after the rebase it is the same point on the ground, every
/// 10 m step stays 10 m, the path rides on in the new metres (its 3D
/// cache moved, the steps appended after it from the moved network), and
/// the sun's bearing on the ground is kept.
#[test]
fn a_ride_across_the_seam_rebases_without_a_jump() {
    let mut set = seam_world();
    let net = Arc::new(RoadNetwork::new(set.graph().unwrap().clone()));
    let mut path = RidePath::start(net, 0, 10.0, true, 0.0, 0);
    let mut frame = RideFrame::default();
    let mut last: Option<(f64, (f64, f64))> = None;
    let mut rebased_at = None;
    // The sun at azimuth 135 (true), as a direction in the drawn metres.
    let sun_dir = |set: &WorldSet, p: [f64; 2]| {
        let b = (135.0 + ZoneFrames::of(set).true_north_deg(p)).to_radians();
        [b.sin(), -b.cos()]
    };
    let mut d = 0.0;
    while d < 2.0 * HALF_M - 200.0 {
        path.extend(d, &mut |j| j.default);
        let s = path.sample(d).position;
        let p = [s[0], s[2]];
        let geo = ZoneFrames::of(&set).geo(p);
        if let Some((d0, g)) = last {
            // 10 m along the path is 10 m on the ground (no jump; the
            // grid's scale, 0.9996 – 1.0003 here, is within the 5 cm).
            let step = ellipsoid_distance_m(g, geo);
            assert!(
                (step - (d - d0)).abs() < 0.05,
                "at {d}: {step} m (path ends at {}, rebased at {rebased_at:?}, frame {frame:?})",
                path.end_m()
            );
        }
        let sun_before = sun_dir(&set, p);
        if let Some(f) = frame.follow(&mut set, p) {
            assert!(rebased_at.is_none(), "one rebase");
            rebased_at = Some(d);
            let net = Arc::new(RoadNetwork::new(set.graph().unwrap().clone()));
            path = path.mapped(net, &f);
            let s2 = path.sample(d).position;
            let p2 = [s2[0], s2[2]];
            // The same place, in the new metres.
            assert!(close(f.apply(p), p2, 1e-6), "{p:?} → {p2:?}");
            assert!((s2[1] - s[1]).abs() < 1e-9);
            let g2 = ZoneFrames::of(&set).geo(p2);
            assert!(ellipsoid_distance_m(geo, g2) < 1e-3);
            // The sun lights the ground from the same side.
            let turned = f.turn(sun_before);
            let after = sun_dir(&set, p2);
            let ang = (turned[0] * after[1] - turned[1] * after[0])
                .asin()
                .to_degrees();
            assert!(ang.abs() < 1e-3, "sun turned by {ang} degrees");
            // The heading too.
            let h0 = path.sample(d).direction;
            assert!((h0[0].hypot(h0[1]) - 1.0).abs() < 1e-6);
        }
        let s = path.sample(d).position;
        last = Some((d, ZoneFrames::of(&set).geo([s[0], s[2]])));
        d += 10.0;
    }
    let at = rebased_at.expect("the frame rebased");
    // The seam is 8 km into the ride: 2 km past it, within a step.
    assert!(
        (at - (HALF_M - 10.0 + 2000.0)).abs() < 30.0,
        "rebased at {at}"
    );
    assert_eq!(frame.member, 1);
    // No U-turn at the seam: the path turns at the east end of the road.
    let (turn, reason) = path.turnaround_ahead(at).unwrap();
    assert_eq!(reason, TurnReason::Boundary);
    assert!(turn > 2.0 * HALF_M - 100.0, "turns at {turn}");
}
