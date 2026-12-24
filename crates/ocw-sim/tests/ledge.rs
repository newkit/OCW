//! The wall between two ways beside each other at different heights (spec
//! 4.8.6 *Rule: the wall stands beside the lower road*) for those who ride
//! there: the lateral limit is the drawn edge's, so nobody steers, leans or
//! drives into it.

use std::sync::Arc;

use ocw_core::{RiderProfile, SIM_DT};
use ocw_sim::physics::{self, RiderState, Steering};
use ocw_sim::ride::{self, Controls};
use ocw_sim::traffic::{lane_centre, world::edge_rule};
use ocw_world::junction::ledge::fixture::{LOWER, LOWER_Z, Shape, UPPER, roads};
use ocw_world::riding_line::EDGE_MARGIN_M;
use ocw_world::{RidePath, RoadNetwork, Track};

/// Rides the lower road towards its other end with `steering`, both ways;
/// the nearest the rider came to the upper road's edge (m, along z).
fn nearest(net: &Arc<RoadNetwork>, s: &Shape, forward: bool, steering: Steering) -> f64 {
    let edge = if forward { LOWER[0] } else { LOWER[1] };
    let offset = if forward { 20.0 } else { 180.0 };
    let mut path = RidePath::start(net.clone(), edge, offset, forward, 0.0, 0);
    path.extend(360.0, &mut |j| j.default);
    let mut st = RiderState {
        speed: 8.0,
        ..Default::default()
    };
    let mut scraping = false;
    let mut near = f64::INFINITY;
    while st.distance < 340.0 {
        ride::tick(
            &mut st,
            &RiderProfile::default(),
            300.0,
            Controls {
                steering,
                ..Default::default()
            },
            &mut scraping,
            &path,
            1.0,
            SIM_DT,
        );
        let limit = physics::road_limit(&path, st.distance);
        // The edge moves in 0.125 m per metre at most, the rider is kept
        // off it once a tick.
        let slack = 0.125 * st.speed * SIM_DT + 1e-9;
        assert!(limit.holds(st.lateral_offset, slack), "{st:?} {limit:?}");
        let p = path.sample(st.distance).offset_position(st.lateral_offset);
        let up = LOWER_Z - s.apart_m + net.edge_span(UPPER, p[0] - 300.0).right;
        near = near.min(p[2] - up);
    }
    near
}

#[test]
fn a_rider_never_reaches_the_wall_whatever_the_steering() {
    let s = Shape {
        twin: false,
        ..Shape::default()
    };
    let net = Arc::new(RoadNetwork::new(roads(&s)));
    for forward in [true, false] {
        let toward = if forward { -1.0 } else { 1.0 };
        for steering in [
            Steering::Lean(0.3 * toward),
            Steering::Auto(9.0 * toward),
            Steering::Auto(0.0),
        ] {
            // The wall takes 0.3 m, the rider keeps the edge margin. (At
            // the ends, where both roads lie at one height, there is no
            // wall and the edges overlap: 1 m.)
            let near = nearest(&net, &s, forward, steering);
            assert!(
                near >= EDGE_MARGIN_M - 1.0 - 0.03,
                "{forward} {steering:?}: {near}"
            );
        }
        // Beside the wall's full height: 0.3 m of wall and the margin.
        let edge = LOWER[usize::from(!forward)];
        let path = RidePath::start(net.clone(), edge, 100.0, forward, 0.0, 0);
        let limit = physics::road_limit(&path, 0.0);
        let most = if forward {
            limit.half - limit.mid
        } else {
            limit.half + limit.mid
        };
        let span = net.edge_span(edge, 100.0);
        assert!((most - (span.left - EDGE_MARGIN_M)).abs() < 1e-9);
        assert!((s.apart_m - 3.5 - span.left - 0.3).abs() < 1e-6);
    }
}

/// The lanes of the cars lie across what is left of the road.
#[test]
fn cars_drive_inside_the_drawn_edges() {
    let s = Shape {
        twin: false,
        apart_m: 5.6,
        ..Shape::default()
    };
    let net = RoadNetwork::new(roads(&s));
    let rule = edge_rule(&net.road_rules().edge(net.edge(0)), net.edge(0).class);
    let half = 0.95;
    for (forward, side) in [(true, 1.0), (false, -1.0)] {
        for at in [5.0, 60.0, 100.0, 199.0] {
            let c = side * lane_centre(&net, &rule, LOWER[0], forward, at, 0);
            let r = net.edge_span(LOWER[0], at);
            assert!(
                c - half >= -r.left && c + half <= r.right,
                "{forward} {at}: {c} in {r:?}"
            );
        }
    }
}
