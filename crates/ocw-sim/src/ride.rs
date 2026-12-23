//! One physics tick of a rider on a track (spec §5.1, §6.1): surface,
//! road edge, automatic slow-down, longitudinal physics and steering. The
//! server, the client's prediction and its extrapolation all use it, so
//! they agree. The track is a fixed route or a free-ride path.

use ocw_core::RiderProfile;
use ocw_world::{RoutePoint, Surface, Track};

use crate::physics::{self, Environment, RiderState, Steering};
use crate::weather::{AtRider, WeatherPhysics};

/// What a rider does besides pedalling.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Controls {
    pub steering: Steering,
    /// Wild mode: not bound to the road (up to [`physics::WILD_LIMIT_M`]).
    pub wild: bool,
    /// Brake key held.
    pub braking: bool,
    /// How long the brake has been on before this tick (s): the brake
    /// starts gently and gets harder the longer it is held
    /// ([`physics::brake_deceleration`]; spec 3.2 *Soft lock at 0 W*).
    pub brake_s: f64,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            steering: Steering::Auto(0.0),
            wild: false,
            braking: false,
            brake_s: 0.0,
        }
    }
}

/// Deceleration of the automatic slow-down before sharp turns and U-turns
/// (m/s², spec §5.2): applied while the rider is faster than the track's
/// speed limit there.
pub const SLOW_DOWN_DECELERATION_MPS2: f64 = 3.0;

/// The riding line at `distance` (m from the centreline, positive =
/// right; spec 5.2.1 *Riding line*, [`ocw_world::riding_line`]): the
/// middle of the lane on the driving side of two-lane roads, a bit off
/// centre on narrow ones, eased along the road. Autodrive's
/// [`Steering::Auto`] holds an offset from it.
pub fn line(track: &dyn Track, distance: f64) -> f64 {
    ocw_world::riding_line::riding_line(track, distance)
}

/// Autodrive's offset from the riding line that holds `state` where it
/// is across the road.
pub fn hold_offset(track: &dyn Track, state: &RiderState) -> f64 {
    state.lateral_offset - line(track, state.distance)
}

/// An offset from the riding line `line` clamped so the target stays on
/// a road `width_m` wide (within [`physics::lateral_limit`]).
pub fn clamp_offset(offset: f64, line: f64, width_m: f64) -> f64 {
    let limit = physics::lateral_limit(width_m);
    (line + offset).clamp(-limit, limit) - line
}

/// The surface under a rider: the road's, or grass beside it.
pub fn surface(track: &dyn Track, state: &RiderState) -> Surface {
    if state.lateral_offset.abs() <= track.road_width_at(state.distance) / 2.0 {
        track.surface_at(state.distance)
    } else {
        Surface::Grass
    }
}

/// Advances `state` by `dt`. `scraping` is whether the rider scraped
/// along the road edge in the previous tick (it slows them down); it is
/// updated for the next one. Still air at the standard density, a dry
/// road: [`tick_in`] without weather.
#[allow(clippy::too_many_arguments)]
pub fn tick(
    state: &mut RiderState,
    profile: &RiderProfile,
    power_w: f64,
    controls: Controls,
    scraping: &mut bool,
    track: &dyn Track,
    drag_factor: f64,
    dt: f64,
) {
    tick_in(
        state,
        profile,
        power_w,
        controls,
        scraping,
        track,
        drag_factor,
        None,
        dt,
    );
}

/// [`tick`] in the session's weather (spec §14 Phase 9, S6; `None`: the
/// weather does not affect the physics – exactly [`tick`]): the wind
/// against the rider's direction of travel, the air density at the
/// rider's height, a wet road's rolling resistance, and its grip on the
/// cornering limits (the automatic slow-down's speed and the lean).
/// Tunnels shelter from wind and rain.
#[allow(clippy::too_many_arguments)]
pub fn tick_in(
    state: &mut RiderState,
    profile: &RiderProfile,
    power_w: f64,
    controls: Controls,
    scraping: &mut bool,
    track: &dyn Track,
    drag_factor: f64,
    weather: Option<&WeatherPhysics>,
    dt: f64,
) {
    let here = Here::at(weather, track, state);
    tick_here(
        state,
        profile,
        power_w,
        controls,
        scraping,
        track,
        drag_factor,
        &here,
        dt,
    );
}

/// Where a rider is when its tick begins: worked out once per rider and
/// tick (realism plan O11) and used by everything that needs it – the
/// drafting's wake, the gradient, the air density, the grip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Here {
    /// The track at the rider's distance.
    pub point: RoutePoint,
    /// The weather at the rider; `None`: it does not affect the physics.
    pub air: Option<AtRider>,
}

impl Here {
    /// The rider in `state` on `track` in `weather`.
    pub fn at(weather: Option<&WeatherPhysics>, track: &dyn Track, state: &RiderState) -> Self {
        let point = track.sample(state.distance);
        Self {
            air: weather.map(|w| crate::weather::at_point(w, track, state, &point)),
            point,
        }
    }

    /// The road's grip under the rider ([`crate::weather::grip`]).
    pub fn grip(&self) -> f64 {
        self.air.map_or(1.0, |a| a.weather.grip)
    }
}

/// [`tick_in`] with the rider's place `here` at hand: it must be
/// [`Here::at`] of this `state` and `track`.
#[allow(clippy::too_many_arguments)]
pub fn tick_here(
    state: &mut RiderState,
    profile: &RiderProfile,
    power_w: f64,
    controls: Controls,
    scraping: &mut bool,
    track: &dyn Track,
    drag_factor: f64,
    here: &Here,
    dt: f64,
) {
    let d = state.distance;
    let point = &here.point;
    // In wild mode's band the road's gradient is felt along the way ridden:
    // across a descent it is flat, beside a curve's inside steeper (spec
    // 5.2.1; on the road and off it in 2D this is the road's own).
    let grade = if controls.wild {
        point.grade
            * physics::band_progress(state.heading, track.curvature(d), state.lateral_offset)
    } else {
        point.grade
    };
    // A wild rider beside the road is not bound by its rules: neither its
    // slow-down before sharp turns nor the U-turn loop's steering.
    let beside_road = controls.wild && state.lateral_offset.abs() > track.road_width_at(d) / 2.0;
    // Wet roads lower the cornering speed (v² ∝ the grip).
    let road_limit = track.speed_limit(d).filter(|_| !beside_road);
    let speed_limit = match &here.air {
        None => road_limit,
        Some(h) => road_limit.map(|v| crate::weather::corner_speed(v, h.weather.grip)),
    };
    // Downhill the slow-down also holds against gravity.
    let slow_down = match speed_limit {
        Some(v) if state.speed > v => {
            SLOW_DOWN_DECELERATION_MPS2 + (-grade).max(0.0) * ocw_core::GRAVITY
        }
        _ => 0.0,
    };
    let scrub = if *scraping {
        physics::EDGE_SCRUB_MPS2
    } else {
        0.0
    };
    let mut env = Environment::with_grade(grade)
        .with_drag_factor(drag_factor)
        .with_brake_held(controls.braking, controls.brake_s)
        .with_surface(surface(track, state))
        .with_extra_deceleration(scrub + slow_down);
    if let Some(h) = &here.air {
        env = env.in_weather(h.wind.head_mps, h.density, h.weather.rolling_factor);
    }
    // Road damage (spec Phase 8 Q12): a bad surface rolls harder, and the
    // wheel's way over it may hit a pothole or a crack (below).
    let feel = track.road_feel();
    let wheel_before = feel.map(|_| crate::road_feel::wheel_at(point, state.lateral_offset));
    if let (Some(map), Some(wheel)) = (feel, wheel_before) {
        env = env.with_rolling_extra(crate::road_feel::rolling_extra_on(map, wheel));
    }
    physics::step(state, profile, power_w, &env, dt);
    let limit = if controls.wild {
        physics::WILD_LIMIT_M
    } else {
        physics::lateral_limit(track.road_width_at(state.distance))
    };
    // Through a U-turn loop (and on its run-up) the rider is steered along
    // the centreline, also when leaning: the loop is centred on it and only
    // as wide as the road (spec §2.2.2). The physics' autodrive target is
    // across the road: autodrive's offset plus the riding line (5.2.1).
    let steering = if track.assisted(state.distance) && !beside_road {
        Steering::Auto(0.0)
    } else {
        match (controls.steering, &here.air) {
            // Less grip, less lean: tan(lean) is the friction a curve needs.
            (Steering::Lean(l), Some(h)) => {
                let cap = crate::weather::lean_limit(h.weather.grip);
                Steering::Lean(l.clamp(-cap, cap))
            }
            (Steering::Auto(offset), _) => Steering::Auto(line(track, state.distance) + offset),
            (s, _) => s,
        }
    };
    // In wild mode on a road-graph path the route does not bind the
    // direction (spec 5.2.1 *Wild mode rides in any direction*): the
    // rider turns square across the road, and on beyond turns round
    // ([`crate::wild::turn_round`]).
    *scraping = if controls.wild && track.turns_round() {
        physics::apply_wild_steering_round(state, steering, track.curvature(state.distance), dt)
    } else {
        physics::apply_steering(
            state,
            steering,
            track.curvature(state.distance),
            limit,
            controls.wild,
            dt,
        )
    };
    // A bump costs a little speed (never a sideways step).
    if let Some(from) = wheel_before
        && let Some(b) =
            crate::road_feel::crossed_between(track, from, crate::road_feel::wheel(track, state))
    {
        state.speed = (state.speed - crate::road_feel::speed_loss(&b, state.speed)).max(0.0);
    }
    stop_at_finish(state, track);
    stop_at_start(state, track);
}

/// Reversing (spec 3.2 *Negative watts reverse*) stops where the track
/// begins: a route's start (0 m, also on a loop: distances are never
/// negative on the wire), a free-ride path's first metre kept. Server and
/// prediction share it.
pub fn stop_at_start(state: &mut RiderState, track: &dyn Track) {
    let begin = track.extent().map_or(0.0, |(from, _)| from).max(0.0);
    if state.distance < begin {
        state.distance = begin;
        state.speed = state.speed.max(0.0);
    }
}

/// At the end of a route that ends ([`Track::finish`]) the rider stops:
/// distance there, speed 0 (spec §5.2). Before, the distance ran on past
/// the end while the avatar, gradient and profile stayed at the last point.
/// Server and prediction share it.
pub fn stop_at_finish(state: &mut RiderState, track: &dyn Track) {
    if let Some(end) = track.finish()
        && state.distance >= end
    {
        state.distance = end;
        state.speed = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::Route;

    fn bend() -> Route {
        // Straight 200 m, then a 90° bend to the left (radius 60 m), then straight.
        let mut pts: Vec<[f64; 3]> = (0..=40).map(|i| [f64::from(i) * 5.0, 0.0, 0.0]).collect();
        for i in 1..=19 {
            let a = f64::from(i) / 19.0 * std::f64::consts::FRAC_PI_2;
            pts.push([200.0 + 60.0 * a.sin(), 0.0, -60.0 + 60.0 * a.cos()]);
        }
        for i in 1..=40 {
            pts.push([260.0, 0.0, -60.0 - f64::from(i) * 5.0]);
        }
        Route::from_points("b", "B", pts, false, 7.0).unwrap()
    }

    fn ride(controls: Controls, seconds: f64) -> (RiderState, bool) {
        let route = bend();
        let profile = RiderProfile::default();
        let mut s = RiderState {
            speed: 9.0,
            ..Default::default()
        };
        let (mut scraping, mut ever) = (false, false);
        for _ in 0..(seconds / 0.02) as usize {
            tick(
                &mut s,
                &profile,
                250.0,
                controls,
                &mut scraping,
                &route,
                1.0,
                0.02,
            );
            ever |= scraping;
        }
        (s, ever)
    }

    #[test]
    fn autodrive_takes_the_bend_manual_riders_have_to_steer() {
        let (auto, scraped) = ride(Controls::default(), 40.0);
        // On the riding line: the middle of the right lane (5.2.1).
        assert!(
            !scraped && (auto.lateral_offset - 1.75).abs() < 0.3,
            "{auto:?}"
        );
        assert!(auto.distance > 300.0);
        // Hands off (upright, manual): the bend sends the rider to the
        // outside edge (right, for a left bend), where it scrapes.
        let manual = Controls {
            steering: Steering::Lean(0.0),
            ..Default::default()
        };
        let (s, scraped) = ride(manual, 40.0);
        assert!(scraped, "{s:?}");
        assert!(
            (s.lateral_offset - physics::lateral_limit(7.0)).abs() < 1e-9,
            "{s:?}"
        );
        // Wild: off the road onto the grass, slower than on the road.
        let wild = Controls {
            wild: true,
            ..manual
        };
        let (w, scraped) = ride(wild, 40.0);
        assert!(!scraped && w.lateral_offset > 3.5, "{w:?}");
        assert!(
            w.distance < auto.distance - 20.0,
            "{} vs {}",
            w.distance,
            auto.distance
        );
    }

    /// Regression: a rider stopped on a 33 % ramp with 200 W (free ride,
    /// after a U-turn) never got going again. The server and the client's
    /// prediction both tick through here.
    #[test]
    fn a_stopped_rider_starts_up_a_steep_ramp() {
        let ramp = Route::from_points(
            "r",
            "R",
            vec![[0.0, 0.0, 0.0], [300.0, 99.0, 0.0]],
            false,
            5.0,
        )
        .unwrap();
        let profile = RiderProfile::default();
        let mut s = RiderState::default();
        let mut scraping = false;
        for _ in 0..(20.0 / 0.02) as usize {
            tick(
                &mut s,
                &profile,
                200.0,
                Controls::default(),
                &mut scraping,
                &ramp,
                1.0,
                0.02,
            );
        }
        // ~0.73 m/s (2.6 km/h) steady.
        assert!((0.65..0.8).contains(&s.speed), "{s:?}");
        assert!(s.distance > 12.0, "{s:?}");
    }

    fn straight() -> Route {
        Route::from_points(
            "s",
            "S",
            vec![[0.0, 0.0, 0.0], [5000.0, 0.0, 0.0]],
            false,
            7.0,
        )
        .unwrap()
    }

    /// Runs `ticks` manual ticks with `lean` and `power_w` on `route`.
    fn lean_for(
        s: &mut RiderState,
        scraping: &mut bool,
        route: &Route,
        lean: f64,
        power_w: f64,
        seconds: f64,
    ) {
        let controls = Controls {
            steering: Steering::Lean(lean),
            ..Default::default()
        };
        for _ in 0..(seconds / 0.02) as usize {
            tick(
                s,
                &RiderProfile::default(),
                power_w,
                controls,
                scraping,
                route,
                1.0,
                0.02,
            );
        }
    }

    /// Regression: steered hard into the edge and then upright, the rider
    /// kept scraping along it and was braked almost to a standstill.
    #[test]
    fn upright_along_the_edge_the_rider_keeps_rolling_and_can_steer_away() {
        let route = straight();
        let limit = physics::lateral_limit(7.0);
        let mut s = RiderState {
            speed: 9.0,
            ..Default::default()
        };
        let mut scraping = false;
        lean_for(&mut s, &mut scraping, &route, 0.4, 250.0, 3.0);
        assert_eq!(s.lateral_offset, limit, "{s:?}");
        assert!(scraping);
        let pushed = s.speed;
        // Upright along the edge: no more scraping, back to cruising speed.
        lean_for(&mut s, &mut scraping, &route, 0.0, 250.0, 10.0);
        assert!(!scraping);
        assert!(s.speed > pushed + 1.0 && s.speed > 8.0, "{pushed} {s:?}");
        // Leaning the other way leaves the edge.
        lean_for(&mut s, &mut scraping, &route, -0.3, 250.0, 1.0);
        assert!(s.lateral_offset < limit - 1.0, "{s:?}");
    }

    /// Regression: stopped at the edge, the scraping brake held a rider
    /// pedalling gently at a standstill for ever.
    #[test]
    fn stopped_at_the_edge_the_rider_gets_going_again() {
        let route = straight();
        let limit = physics::lateral_limit(7.0);
        let mut s = RiderState {
            lateral_offset: limit,
            ..Default::default()
        };
        // As after pushing into the edge until stopped.
        let mut scraping = true;
        lean_for(&mut s, &mut scraping, &route, -0.1, 100.0, 3.0);
        assert!(s.speed > 2.0, "{s:?}");
        assert!(s.lateral_offset < limit - 0.5, "{s:?}");
    }

    #[test]
    fn the_slow_down_holds_on_steep_descents() {
        use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
        use ocw_world::{RidePath, RoadNetwork};
        // A 600 m descent at 12 %, then a 90° turn into a flat road, plus a
        // third arm so the corner is a junction.
        let e = |id: u64, a: u32, b: u32, p: Vec<[f64; 2]>, prof: Vec<f64>| Edge {
            id: EdgeId(id),
            from: VertexId(a),
            to: VertexId(b),
            points: p,
            class: RoadClass::Secondary,
            name: None,
            width_m: 6.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: id as i64,
            profile: prof,
        };
        let descent: Vec<f64> = (0..=120).map(|i| 72.0 - f64::from(i) * 0.6).collect();
        let graph = RoadGraph {
            vertices: vec![[0.0, 0.0], [600.0, 0.0], [600.0, 400.0], [1000.0, 0.0]],
            edges: vec![
                e(1, 0, 1, vec![[0.0, 0.0], [600.0, 0.0]], descent),
                e(2, 1, 2, vec![[600.0, 0.0], [600.0, 400.0]], vec![0.0; 81]),
                e(3, 1, 3, vec![[600.0, 0.0], [1000.0, 0.0]], vec![0.0; 81]),
            ],
            boundary_vertices: Default::default(),
        };
        let net = std::sync::Arc::new(RoadNetwork::new(graph));
        let mut path = RidePath::start(net, 0, 0.0, true, 0.0, 0);
        let profile = RiderProfile::default();
        let mut s = RiderState::default();
        let mut scraping = false;
        let mut at_corner = None;
        for _ in 0..(120 * 50) {
            // Turn right at the bottom.
            path.extend_at_speed(s.distance, s.speed, &mut |j| {
                j.exits.iter().position(|x| x.angle_deg > 45.0).unwrap()
            });
            tick(
                &mut s,
                &profile,
                250.0,
                Controls::default(),
                &mut scraping,
                &path,
                1.0,
                0.02,
            );
            if at_corner.is_none() && s.distance >= 597.0 {
                at_corner = Some(s.speed);
            }
        }
        // ~60 km/h down the hill, ~22 km/h through the corner.
        let v = at_corner.unwrap();
        assert!(v < 7.0, "{} km/h at the corner", v * 3.6);
        assert!(s.distance > 700.0);
    }

    /// Regression: the U-turn loop (4 m radius, 8 m wide) left narrow roads,
    /// and riders kept their lateral offset through it, so the avatar
    /// dropped off the road surface during the turn.
    #[test]
    fn u_turns_stay_on_the_road() {
        use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
        use ocw_world::{RidePath, RoadNetwork};
        for (width, start_lateral) in [(3.0, 0.9), (5.0, 1.9), (6.5, -2.6), (7.5, 3.1)] {
            let graph = RoadGraph {
                vertices: vec![[0.0, 0.0], [1200.0, 0.0]],
                edges: vec![Edge {
                    id: EdgeId(1),
                    from: VertexId(0),
                    to: VertexId(1),
                    points: vec![[0.0, 0.0], [1200.0, 0.0]],
                    class: RoadClass::Tertiary,
                    name: None,
                    width_m: width,
                    bridge: false,
                    tunnel: false,
                    dead_end_m: None,
                    boundary: false,
                    oneway: Oneway::No,
                    bike: Default::default(),
                    osm_way: 1,
                    profile: Vec::new(),
                }],
                boundary_vertices: Default::default(),
            };
            let net = std::sync::Arc::new(RoadNetwork::new(graph));
            let mut path = RidePath::start(net, 0, 400.0, true, 0.0, 0);
            path.extend(0.0, &mut |j| j.default);
            let profile = RiderProfile::default();
            let mut s = RiderState {
                speed: 9.0,
                lateral_offset: start_lateral,
                ..Default::default()
            };
            let controls = Controls {
                steering: Steering::Auto(start_lateral),
                ..Default::default()
            };
            let mut scraping = false;
            let mut turned_at = None;
            let mut worst: f64 = 0.0;
            for _ in 0..(40 * 50) {
                if turned_at.is_none() && s.distance > 50.0 {
                    turned_at = path.u_turn(s.distance, s.speed);
                    assert!(turned_at.is_some());
                }
                tick(
                    &mut s,
                    &profile,
                    200.0,
                    controls,
                    &mut scraping,
                    &path,
                    1.0,
                    0.02,
                );
                // Where the rider is: sideways from the road's centreline.
                let at = path.sample(s.distance).offset_position(s.lateral_offset);
                worst = worst.max(at[2].abs());
            }
            // Back on the way west, well after the loop.
            assert!(
                path.sample(s.distance).direction[0] < -0.99,
                "{width}: {s:?}"
            );
            let (at, _) = path.turnaround_ahead(0.0).unwrap();
            assert!(s.distance > at + 100.0, "{width}: {s:?}");
            assert!(
                worst <= width / 2.0 + 0.05,
                "{width} m road: {worst:.2} m from the centreline"
            );
        }
    }

    #[test]
    fn gravel_rolls_slower_than_asphalt() {
        let flat = Route::from_points(
            "f",
            "F",
            vec![[0.0, 0.0, 0.0], [5000.0, 0.0, 0.0]],
            false,
            6.0,
        )
        .unwrap();
        let gravel = flat
            .clone()
            .with_surfaces(vec![(0.0, 5000.0, Surface::Gravel)]);
        let profile = RiderProfile::default();
        let go = |route: &Route| {
            let mut s = RiderState::default();
            let mut scraping = false;
            for _ in 0..3000 {
                tick(
                    &mut s,
                    &profile,
                    200.0,
                    Controls::default(),
                    &mut scraping,
                    route,
                    1.0,
                    0.02,
                );
            }
            s.speed
        };
        let (a, g) = (go(&flat), go(&gravel));
        assert!(a > g + 0.5, "asphalt {a}, gravel {g}");
        assert_eq!(
            surface(
                &flat,
                &RiderState {
                    lateral_offset: 3.5,
                    ..Default::default()
                }
            ),
            Surface::Grass
        );
    }
}
