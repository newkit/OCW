//! A group of riders ridden on without the server (spec 6.2.1 *The group
//! rides on in a drop*).
//!
//! When a client hears nothing from the server, everybody still rides
//! there: the server keeps each rider's last power. [`tick`] is what one
//! of them does in a physics tick, in the server's order and with its
//! code – the shelter of the riders ahead, autodrive's avoidance, the
//! physics on the road's gradient, the virtual brake – so the client can
//! ride its copies of the others on and its own prediction keeps the
//! draft and the gaps it has on the server.

use ocw_core::{RiderProfile, SIM_DT};
use ocw_world::Track;

use crate::avoid::{self, AvoidState};
use crate::physics::{self, RiderState, Steering};
use crate::ride::{self, Controls};
use crate::weather::WeatherPhysics;

/// One rider of the group.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub state: RiderState,
    pub profile: RiderProfile,
    /// The last known power (W), kept as the server keeps it.
    pub power_w: f64,
    /// The offset from the riding line it holds (m).
    pub offset_m: f64,
    pub avoid: AvoidState,
    pub scraping: bool,
}

impl Member {
    /// A rider at `state` on `track`: it keeps the line it rides now.
    pub fn new(state: RiderState, profile: RiderProfile, power_w: f64, track: &dyn Track) -> Self {
        let offset_m = ride::hold_offset(track, &state);
        Self {
            state,
            profile,
            power_w,
            offset_m,
            avoid: AvoidState::default(),
            scraping: false,
        }
    }

    /// The lateral place it steers to now (m).
    pub fn target_m(&self, track: &dyn Track) -> f64 {
        self.avoid
            .pass_m
            .unwrap_or_else(|| ride::line(track, self.state.distance) + self.offset_m)
    }
}

/// Another rider as a member sees it: its distance along the member's
/// track (m), across (m), where it steers to (m), its speed (m/s).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Near {
    pub distance: f64,
    pub lateral_m: f64,
    pub target_m: f64,
    pub speed: f64,
    pub fallen: bool,
}

/// What holds for the whole group in a tick.
#[derive(Debug, Clone, Copy, Default)]
pub struct Rules<'a> {
    pub weather: Option<&'a WeatherPhysics>,
    /// The loop's length (a route that is one).
    pub loop_m: Option<f64>,
    /// Collisions are on: autodrive avoids the others.
    pub avoid: bool,
    pub overtake_left: bool,
}

/// Rides `m` on by one physics tick on `track` among `near` (everybody's
/// places at the start of the tick).
pub fn tick(m: &mut Member, track: &dyn Track, near: &[Near], rules: &Rules) {
    let d = m.state.distance;
    let line = ride::line(track, d);
    let ahead = near
        .iter()
        .filter(|n| !n.fallen)
        .map(|n| (n.distance, n.lateral_m));
    let me = (d, m.state.lateral_offset);
    let drag = match rules.weather {
        None => crate::drafting::drag_factor(me, ahead),
        Some(w) => {
            let here = crate::weather::at_rider(w, track, &m.state);
            let drift = crate::weather::wake_drift(here.wind, m.state.speed);
            crate::drafting::drag_factor_in_wind(me, ahead, drift)
        }
    };
    let (mut offset, mut cap) = (m.offset_m, None);
    if rules.avoid {
        let others: Vec<avoid::Other> = near
            .iter()
            .filter_map(|n| {
                let mut ahead_m = n.distance - d;
                if let Some(l) = rules.loop_m {
                    ahead_m -= l * (ahead_m / l).round();
                }
                (ahead_m.abs() < 80.0).then(|| {
                    if n.fallen {
                        avoid::Other::fallen(ahead_m, n.lateral_m)
                    } else {
                        avoid::Other::rider(ahead_m, n.lateral_m, n.target_m, n.speed)
                    }
                })
            })
            .collect();
        let width = track.road_width_at(d);
        let plan = avoid::plan(
            &avoid::Me {
                lateral_m: m.state.lateral_offset,
                speed: m.state.speed,
                lane_m: line + m.offset_m,
                limit_m: physics::lateral_limit(width),
                road_width_m: width,
                grip: crate::weather::grip(rules.weather, track, &m.state),
                gap: avoid::GapAhead::on(track, d),
            },
            &others,
            rules.overtake_left,
            &mut m.avoid,
        );
        offset = plan.target_m - line;
        cap = plan.speed_cap;
    }
    ride::tick_in(
        &mut m.state,
        &m.profile,
        m.power_w,
        Controls {
            steering: Steering::Auto(offset),
            ..Controls::default()
        },
        &mut m.scraping,
        track,
        drag,
        rules.weather,
        SIM_DT,
    );
    if let Some(c) = cap {
        m.state.speed = avoid::brake_to(m.state.speed, c, SIM_DT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{RiderInput, Session};
    use ocw_world::Route;

    /// A line of six ridden on by [`tick`] for 25 s stays with the same
    /// line in the server's session: over hills, in each other's draft,
    /// the stronger ones held behind the weaker.
    #[test]
    fn a_group_rides_on_as_in_the_servers_session() {
        let route = Route::test_hills();
        let mut s = Session::new(route.clone());
        s.set_collisions(true);
        let watts = [230.0, 245.0, 225.0, 240.0, 235.0, 250.0];
        let ids: Vec<_> = watts
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let id = s.add_rider(format!("Rider {i}"), RiderProfile::default());
                s.apply_input(
                    id,
                    1,
                    RiderInput {
                        power_w: *w,
                        ..Default::default()
                    },
                );
                id
            })
            .collect();
        for _ in 0..50 * 40 {
            s.step();
        }
        let mut group: Vec<Member> = ids
            .iter()
            .zip(watts)
            .map(|(id, w)| {
                Member::new(
                    s.rider_state(*id).unwrap(),
                    RiderProfile::default(),
                    w,
                    &route,
                )
            })
            .collect();
        let from = group[0].state.distance;
        for _ in 0..50 * 25 {
            s.step();
            let now: Vec<Near> = group
                .iter()
                .map(|m| Near {
                    distance: m.state.distance,
                    lateral_m: m.state.lateral_offset,
                    target_m: m.target_m(&route),
                    speed: m.state.speed,
                    fallen: false,
                })
                .collect();
            for (i, m) in group.iter_mut().enumerate() {
                let near: Vec<Near> = now
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != i)
                    .map(|(_, n)| *n)
                    .collect();
                let rules = Rules {
                    loop_m: Some(route.length()),
                    avoid: true,
                    ..Default::default()
                };
                tick(m, &route, &near, &rules);
            }
        }
        assert!(group[0].state.distance - from > 150.0, "they rode");
        for (id, m) in ids.iter().zip(&group) {
            let there = s.rider_state(*id).unwrap();
            let off = (there.distance - m.state.distance).abs();
            assert!(off < 2.0, "{id}: {off:.2} m from the session's");
        }
    }
}
