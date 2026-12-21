//! Wild mode rides in any direction (spec 5.2.1 *Wild mode rides in any
//! direction*, 2.2.1): on a road-graph path – a free ride or a route ride –
//! the route does not bind a wild rider's direction. The rider turns square
//! across the road ([`physics::WILD_TURN_HEADING`]); leaning on beyond, the
//! path turns round ([`turn_round`]): it is rebuilt from where the rider is
//! along the same road the other way, and the rider's lateral offset and
//! heading are taken over into it ([`reframe`]) – where the rider is and
//! where they ride stay exactly the same. From there they ride against the
//! route (off the route: the route's notice says so, J brings them back),
//! take any exit, or turn round again. The game server decides
//! ([`crate::session::Session`]); the client takes the server's new path
//! into its prediction with [`reframe`]. Pure and deterministic.

use ocw_world::{RidePath, Track};

use crate::physics::{self, RiderState, Steering};

/// Whether a wild rider riding with `steering` turns round now: square
/// across the road ([`physics::WILD_TURN_HEADING`]) and still leaning on
/// into the turn. Riding straight across (no lean, or leaning back) does
/// not turn round.
pub fn turns_round(state: &RiderState, steering: Steering) -> bool {
    state.heading.abs() >= physics::WILD_TURN_HEADING - 1e-9
        && matches!(steering, Steering::Lean(l) if l * state.heading > 0.0)
}

/// The path turned round for a wild rider on `path` in `state` riding with
/// `steering` ([`turns_round`]), and the rider's state on it: the same
/// place and direction of travel, the distance going on from where it is.
/// `None` if the rider does not turn round (or rides a U-turn loop).
pub fn turn_round(
    path: &RidePath,
    state: &RiderState,
    steering: Steering,
) -> Option<(RidePath, RiderState)> {
    if !turns_round(state, steering) {
        return None;
    }
    let next = path.turned_round(state.distance)?;
    let st = reframe(path, &next, state);
    Some((next, st))
}

/// `state` on track `from` expressed on track `to` at the same distance:
/// the lateral offset and heading that put the rider at the same place,
/// riding the same way (speed, distance and the curvature ridden kept).
/// For a path turned round this mirrors them: heading `h` becomes `h ∓ π`,
/// the offset changes side.
pub fn reframe(from: &dyn Track, to: &dyn Track, state: &RiderState) -> RiderState {
    let a = from.sample(state.distance);
    let at = a.offset_position(state.lateral_offset);
    let (s, c) = state.heading.sin_cos();
    // The direction of travel (heading positive = right, as the off-road
    // tracks turn it).
    let dir = [
        a.direction[0] * c - a.direction[1] * s,
        a.direction[0] * s + a.direction[1] * c,
    ];
    let b = to.sample(state.distance);
    let n = b.direction;
    let right = b.right();
    let mut out = *state;
    out.lateral_offset = (at[0] - b.position[0]) * right[0] + (at[2] - b.position[2]) * right[1];
    out.heading = (n[0] * dir[1] - n[1] * dir[0]).atan2(n[0] * dir[0] + n[1] * dir[1]);
    out
}

/// [`reframe`] where `to` passes the rider: `None` when the rider is more
/// than `max_m` along it from its point at the same distance, or more than
/// `max_m` farther beside it than beside `from` (a teleport, a new place –
/// not the same road turned round).
pub fn reframe_near(
    from: &dyn Track,
    to: &dyn Track,
    state: &RiderState,
    max_m: f64,
) -> Option<RiderState> {
    let out = reframe(from, to, state);
    let a = from.sample(state.distance);
    let at = a.offset_position(state.lateral_offset);
    let b = to.sample(state.distance);
    let along = (at[0] - b.position[0]) * b.direction[0] + (at[2] - b.position[2]) * b.direction[1];
    (along.abs() <= max_m && out.lateral_offset.abs() <= state.lateral_offset.abs() + max_m)
        .then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ride::{self, Controls};
    use ocw_core::RiderProfile;
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
    use ocw_world::{RoadNetwork, RoutePlan, Segment};
    use std::sync::Arc;

    /// A straight two-way road west – east, 2 km, with a junction in the
    /// middle (a side road north), so paths have somewhere to go.
    fn net() -> Arc<RoadNetwork> {
        let vertices = vec![[0.0, 0.0], [1000.0, 0.0], [2000.0, 0.0], [1000.0, -800.0]];
        let edges = [(0u32, 1u32), (1, 2), (1, 3)]
            .iter()
            .enumerate()
            .map(|(k, &(a, b))| Edge {
                id: EdgeId(100 + k as u64),
                from: VertexId(a),
                to: VertexId(b),
                points: vec![vertices[a as usize], vertices[b as usize]],
                class: RoadClass::Tertiary,
                name: Some(format!("Road {k}")),
                width_m: 6.0,
                bridge: false,
                tunnel: false,
                dead_end_m: None,
                boundary: false,
                oneway: Oneway::No,
                bike: Default::default(),
                osm_way: k as i64,
                profile: Vec::new(),
            })
            .collect();
        Arc::new(RoadNetwork::new(RoadGraph {
            edges,
            vertices,
            boundary_vertices: Default::default(),
        }))
    }

    /// The route: east along the road, 0 → 1 → 2.
    fn plan(net: &Arc<RoadNetwork>) -> Arc<RoutePlan> {
        let steps = vec![Segment::whole(net, 0, true), Segment::whole(net, 1, true)];
        Arc::new(RoutePlan::new(net, "East", steps, false).unwrap())
    }

    fn wild(lean: f64) -> Controls {
        Controls {
            steering: Steering::Lean(lean),
            wild: true,
            braking: false,
            brake_s: 0.0,
        }
    }

    /// The direction of travel in the world (x, z).
    fn travel(track: &dyn Track, st: &RiderState) -> [f64; 2] {
        let p = track.sample(st.distance);
        let (s, c) = st.heading.sin_cos();
        [
            p.direction[0] * c - p.direction[1] * s,
            p.direction[0] * s + p.direction[1] * c,
        ]
    }

    /// Rides `path` wild with `lean` for `seconds` at a steady power,
    /// turning round as the server does; returns the path and state.
    fn ride_wild(
        mut path: RidePath,
        mut st: RiderState,
        lean: f64,
        seconds: f64,
    ) -> (RidePath, RiderState, u32) {
        let profile = RiderProfile::default();
        let mut scraping = false;
        let mut turns = 0;
        for _ in 0..(seconds / ocw_core::SIM_DT) as usize {
            path.extend(st.distance, &mut |j| j.default);
            ride::tick(
                &mut st,
                &profile,
                200.0,
                wild(lean),
                &mut scraping,
                &path,
                1.0,
                ocw_core::SIM_DT,
            );
            if let Some((p, s)) = turn_round(&path, &st, Steering::Lean(lean)) {
                path = p;
                st = s;
                turns += 1;
            }
        }
        (path, st, turns)
    }

    /// Rides wild with `lean` until travelling along x in direction `sign`
    /// (east 1, west -1; within ~18°), at most 20 s.
    fn turn_until(
        mut path: RidePath,
        mut st: RiderState,
        lean: f64,
        sign: f64,
    ) -> (RidePath, RiderState, u32) {
        let mut turns = 0;
        for _ in 0..200 {
            let t;
            (path, st, t) = ride_wild(path, st, lean, 0.1);
            turns += t;
            if travel(&path, &st)[0] * sign > 0.95 {
                break;
            }
        }
        (path, st, turns)
    }

    /// The user's report (2026-12-12, Sterzo test rides): in wild mode with
    /// a route loaded the rider could not turn round – the band held them
    /// at ~83° to the road. Leaning on turns them round: they ride west,
    /// against the route, and keep going; the route says off the route.
    #[test]
    fn a_wild_rider_turns_round_and_rides_against_the_route() {
        let net = net();
        let plan = plan(&net);
        let mut path = RidePath::on_route(net, plan, 0.0, 0);
        path.extend(0.0, &mut |j| j.default);
        let st = RiderState {
            distance: 300.0,
            speed: 6.0,
            ..Default::default()
        };
        assert!(path.on_route_at(300.0));
        // Lean right: east → south → west.
        let (path, st, turns) = turn_until(path, st, 0.3, -1.0);
        assert_eq!(turns, 1, "turned round once");
        let dir = travel(&path, &st);
        assert!(
            dir[0] < -0.9,
            "riding west, against the route: {dir:?} {st:?}"
        );
        assert!(!path.on_route_at(st.distance), "off the route");
        // Straight on west for 20 s: it keeps going (nothing turns it back).
        let x0 = path.sample(st.distance).offset_position(st.lateral_offset)[0];
        let (path, st, turns) = ride_wild(path, st, 0.0, 20.0);
        assert_eq!(turns, 0);
        let x1 = path.sample(st.distance).offset_position(st.lateral_offset)[0];
        assert!(x1 < x0 - 80.0, "rode on west: {x0} → {x1}");
        assert!(travel(&path, &st)[0] < -0.9);
        assert!(st.speed > 4.0, "{st:?}");
    }

    /// Turning round keeps the rider exactly where they are, riding the same
    /// way: heading and offset are mirrored into the reversed path.
    #[test]
    fn turning_round_keeps_the_place_and_direction() {
        let net = net();
        let mut path = RidePath::start(net, 0, 100.0, true, 0.0, 0);
        path.extend(0.0, &mut |j| j.default);
        let st = RiderState {
            distance: 350.0,
            speed: 5.0,
            lateral_offset: 2.5,
            heading: physics::WILD_TURN_HEADING,
            turn_curvature: 0.05,
        };
        assert!(
            turn_round(&path, &st, Steering::Lean(0.0)).is_none(),
            "no lean: across"
        );
        assert!(
            turn_round(&path, &st, Steering::Lean(-0.2)).is_none(),
            "leaning back"
        );
        let (next, s) = turn_round(&path, &st, Steering::Lean(0.2)).expect("turns round");
        let before = path.sample(st.distance).offset_position(st.lateral_offset);
        let after = next.sample(s.distance).offset_position(s.lateral_offset);
        assert!((before[0] - after[0]).abs() < 1e-6 && (before[2] - after[2]).abs() < 1e-6);
        let (d0, d1) = (travel(&path, &st), travel(&next, &s));
        assert!((d0[0] - d1[0]).abs() < 1e-9 && (d0[1] - d1[1]).abs() < 1e-9);
        assert!((s.lateral_offset + 2.5).abs() < 1e-6, "{s:?}");
        assert!(
            (s.heading + physics::WILD_TURN_HEADING).abs() < 1e-9,
            "{s:?}"
        );
        assert_eq!((s.distance, s.speed), (st.distance, st.speed));
        assert!(
            next.sample(s.distance + 10.0).position[0] < 450.0 - 9.0,
            "west"
        );
        assert_eq!(next.first_index(), path.next_index());
    }

    /// Outside wild mode nothing changes: the rider stays within ~17° of
    /// the road and the route's direction (spec 5.2.1).
    #[test]
    fn without_wild_mode_the_route_keeps_its_direction() {
        let net = net();
        let plan = plan(&net);
        let mut path = RidePath::on_route(net, plan, 0.0, 0);
        let mut st = RiderState {
            distance: 300.0,
            speed: 6.0,
            ..Default::default()
        };
        let profile = RiderProfile::default();
        let mut scraping = false;
        let controls = Controls {
            steering: Steering::Lean(0.3),
            wild: false,
            braking: false,
            brake_s: 0.0,
        };
        for _ in 0..400 {
            path.extend(st.distance, &mut |j| j.default);
            ride::tick(
                &mut st,
                &profile,
                200.0,
                controls,
                &mut scraping,
                &path,
                1.0,
                ocw_core::SIM_DT,
            );
            assert!(st.heading.abs() <= physics::MAX_HEADING + 1e-9);
            assert!(turn_round(&path, &st, controls.steering).is_none());
        }
        assert!(path.on_route_at(st.distance));
    }

    /// Riding against the route and turning round again onto the route's
    /// direction rejoins it where the rider is (the step left at is kept).
    #[test]
    fn turning_back_rejoins_the_route() {
        let net = net();
        let plan = plan(&net);
        let mut path = RidePath::on_route(net, plan, 0.0, 0);
        path.extend(0.0, &mut |j| j.default);
        let st = RiderState {
            distance: 300.0,
            speed: 6.0,
            ..Default::default()
        };
        let (path, st, _) = turn_until(path, st, 0.3, -1.0);
        assert!(!path.on_route_at(st.distance));
        let (path, st, turns) = turn_until(path, st, -0.3, 1.0);
        assert_eq!(turns, 1);
        assert!(travel(&path, &st)[0] > 0.9, "east again");
        assert!(path.on_route_at(st.distance), "back on the route");
        let p = path.route_progress(st.distance).unwrap();
        assert!(p.on_route && p.done_m > 200.0 && p.done_m < 400.0, "{p:?}");
    }
}
