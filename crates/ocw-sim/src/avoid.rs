//! Autodrive avoidance (spec §14 Phase 12, 12D): autodrive riders and
//! every bot look ahead along their path for riders and fallen bikes in
//! their line. When the time to collision falls below [`TTC_S`] they move
//! their line to the free side – overtaking on the region's side (the left
//! in right-hand traffic countries), on narrow roads either side – and
//! move back once past; when both sides are blocked they hold back at a
//! [`HOLD_GAP_M`] wheel gap (braking virtually: the speed above the one in
//! front is shed; the rider's power still counts, so a strong rider sits
//! on the wheel until there is a gap).
//!
//! On a slippery road (spec §14 Phase 9 S6: the road's grip below 1)
//! autodrive looks further ahead and reacts earlier – the look-ahead and
//! the time to collision grow by 1 / grip – and holds back more gently, so
//! a bot field stays clear of each other on a wet or icy road as well
//! (braking and steering need more room there). On a dry road (grip 1) the
//! plan is exactly the dry one.
//!
//! Pure; the same code on the server (every autodrive rider and bot) and
//! on the client (the own rider's prediction), so they agree. Manual
//! riders get no help.

use crate::collide::{BODY_LENGTH_M, BODY_WIDTH_M};

/// Look-ahead: this many seconds of riding, at least [`MIN_LOOKAHEAD_M`].
pub const LOOKAHEAD_S: f64 = 4.0;
pub const MIN_LOOKAHEAD_M: f64 = 15.0;
/// Below this time to collision autodrive moves its line (s).
pub const TTC_S: f64 = 3.0;
/// The wheel gap autodrive holds behind a rider it cannot pass (m).
pub const HOLD_GAP_M: f64 = 0.5;
/// How strongly the gap is held: the allowed speed above the one in front
/// per metre of gap beyond [`HOLD_GAP_M`] (1/s).
pub const HOLD_GAIN: f64 = 1.5;
/// The virtual brake's deceleration (m/s²): the speed above the cap is
/// shed at most this fast – a hard stop of an upright bike (0.5 g, near
/// where the rear wheel lifts), never at once. A rider level beside, a
/// few millimetres ahead, counts as in front (its cap lies 3–4 m/s below
/// the speed); shed in one tick that was a 17 g stop, and on the client a
/// few millimetres of prediction error put the cap on or off (spec 6.3).
pub const VIRTUAL_BRAKE_MPS2: f64 = 5.0;
/// Clearance kept beside the other rider when passing, between the
/// footprints (m).
pub const PASS_CLEARANCE_M: f64 = 0.4;
/// Riders this close sideways (between footprints, m) are in the line.
pub const LINE_CLEARANCE_M: f64 = 0.25;
/// Roads narrower than this may be passed on either side (m).
pub const NARROW_ROAD_M: f64 = 4.5;
/// From this width a road has two lanes (m; the riding line's rule)…
pub const TWO_LANE_ROAD_M: f64 = ocw_world::riding_line::TWO_LANE_MIN_WIDTH_M;
/// … and a passing line goes at most this far over its centreline (m):
/// riders ride on their side, passing on the inside of the own lane; a
/// third abreast may reach over the line, no further.
pub const FAR_SIDE_M: f64 = 1.0;
/// How long a change of line takes, for riders closing from behind (s).
pub const CHANGE_S: f64 = 2.0;

/// Another rider (or a fallen bike) seen from the avoiding rider, in its
/// path frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Other {
    /// Distance ahead along the path (m; negative = behind).
    pub ahead_m: f64,
    /// Lateral offset (m, positive = right).
    pub lateral_m: f64,
    /// The line it steers to (its lateral target; a fallen bike: where it lies).
    pub target_m: f64,
    pub speed: f64,
    /// Half its footprint's length and width (m).
    pub half_length: f64,
    pub half_width: f64,
}

impl Other {
    /// A riding rider.
    pub fn rider(ahead_m: f64, lateral_m: f64, target_m: f64, speed: f64) -> Self {
        Self {
            ahead_m,
            lateral_m,
            target_m,
            speed,
            half_length: BODY_LENGTH_M / 2.0,
            half_width: BODY_WIDTH_M / 2.0,
        }
    }

    /// A fallen rider and bike lying on the road.
    pub fn fallen(ahead_m: f64, lateral_m: f64) -> Self {
        Self {
            ahead_m,
            lateral_m,
            target_m: lateral_m,
            speed: 0.0,
            half_length: crate::collide::FALLEN_LENGTH_M / 2.0,
            half_width: crate::collide::FALLEN_WIDTH_M / 2.0,
        }
    }
}

/// The avoiding rider.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Me {
    pub lateral_m: f64,
    pub speed: f64,
    /// The rider's own line (the autodrive target the rider chose).
    pub lane_m: f64,
    /// Largest offset either side ([`crate::physics::lateral_limit`]).
    pub limit_m: f64,
    pub road_width_m: f64,
    /// The road's grip under the rider (S6; 1 = dry, also when the weather
    /// does not affect the physics).
    pub grip: f64,
    /// The gap of a "Road closed" barrier near the rider (spec 18D / 18L):
    /// passes only where they stay in it, and the line goes through it.
    pub gap: Option<GapAhead>,
}

/// A "Road closed" barrier's gap near a rider (spec 18D / 18L,
/// [`ocw_world::closure_gates`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GapAhead {
    pub gate: ocw_world::closure_gates::PathGate,
    /// The rider's path distance.
    pub distance: f64,
}

impl GapAhead {
    /// The barrier whose gap applies to a rider at `distance` on `track`.
    pub fn on(track: &dyn ocw_world::Track, distance: f64) -> Option<Self> {
        let gate = track.line_gate(distance)?;
        (gate.weight(distance) > 0.0).then_some(Self { gate, distance })
    }

    /// The lines a rider may hold through the gap (lo, hi).
    fn window(&self) -> (f64, f64) {
        let c = ocw_world::closure_gates::GAP_CLEAR_M;
        let (lo, hi) = (self.gate.gap.0 + c, self.gate.gap.1 - c);
        if lo > hi {
            let m = (self.gate.gap.0 + self.gate.gap.1) / 2.0;
            (m, m)
        } else {
            (lo, hi)
        }
    }

    fn allows(&self, lane: f64) -> bool {
        let (lo, hi) = self.window();
        lane >= lo - 1e-9 && lane <= hi + 1e-9
    }
}

/// How much earlier autodrive reacts on a road of `grip`: 1 / grip (at
/// most 1 / [`crate::collide::MIN_CRASH_SCALE`]); exactly 1 when dry.
pub fn caution(grip: f64) -> f64 {
    1.0 / crate::collide::crash_scale(grip)
}

/// What autodrive keeps between ticks: the line it moved to while passing.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AvoidState {
    pub pass_m: Option<f64>,
}

/// This tick's avoidance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plan {
    /// The lateral target to steer to.
    pub target_m: f64,
    /// Ride no faster than this (m/s; the virtual brake), if set.
    pub speed_cap: Option<f64>,
    /// Blocked on both sides: holding back behind a rider.
    pub holding: bool,
}

/// `speed` after one tick of `dt` s of the virtual brake towards `cap`
/// (m/s): at most [`VIRTUAL_BRAKE_MPS2`] × `dt` slower, never below the
/// cap; at or under the cap unchanged. The server and the prediction
/// both brake with it.
pub fn brake_to(speed: f64, cap: f64, dt: f64) -> f64 {
    if speed > cap {
        (speed - VIRTUAL_BRAKE_MPS2 * dt).max(cap)
    } else {
        speed
    }
}

/// The overtaking side from the region's traffic side: `true` = pass on
/// the left (right-hand traffic).
pub fn overtake_left(left_hand_traffic: bool) -> bool {
    !left_hand_traffic
}

fn half_w() -> f64 {
    BODY_WIDTH_M / 2.0
}

fn half_l() -> f64 {
    BODY_LENGTH_M / 2.0
}

/// Whether `o` lies (now or within `horizon` s, closing at its relative
/// speed) between `from` and `to` metres ahead.
fn within(o: &Other, me: &Me, from: f64, to: f64, horizon: f64) -> bool {
    let later = o.ahead_m + (o.speed - me.speed) * horizon;
    let (lo, hi) = (o.ahead_m.min(later), o.ahead_m.max(later));
    hi >= from && lo <= to
}

/// Whether `o` is in the line at `lane` (by where it is or where it goes).
fn in_line(o: &Other, lane: f64, extra: f64) -> bool {
    // (1e-6: a rider exactly a clearance away is not in the line.)
    let clear = half_w() + o.half_width + extra - 1e-6;
    (o.lateral_m - lane).abs() < clear || (o.target_m - lane).abs() < clear
}

/// Whether the line at `lane` is free from just behind to the look-ahead,
/// and nobody rides beside between the rider and it.
fn free(lane: f64, me: &Me, others: &[Other], ahead_m: f64) -> bool {
    if lane.abs() > me.limit_m + 1e-9 {
        return false;
    }
    let (lo, hi) = (me.lateral_m.min(lane), me.lateral_m.max(lane));
    !others.iter().any(|o| {
        let reach = half_l() + o.half_length;
        let in_lane = in_line(o, lane, LINE_CLEARANCE_M)
            && within(o, me, -(reach + 1.0), ahead_m + reach, CHANGE_S);
        // Beside: anywhere between here and the new line.
        let clear = half_w() + o.half_width + LINE_CLEARANCE_M;
        let beside = o.lateral_m > lo - clear
            && o.lateral_m < hi + clear
            && within(o, me, -(reach + 0.5), reach + 0.5, 1.0);
        in_lane || beside
    })
}

/// Whether a rider may go back to its own line at `lane` (after a pass,
/// or from its start place to the riding line, spec 5.2.1): nobody closing
/// on it there from just behind, nobody beside between here and there or
/// alongside near it, and anyone ahead in it far enough and not so slow
/// that it would have to pass again at once (a rider riding the line
/// ahead at the same pace does not keep the others out of it).
fn free_to_return(lane: f64, me: &Me, others: &[Other], caution: f64) -> bool {
    if lane.abs() > me.limit_m + 1e-9 || alongside_near(lane, me, others) {
        return false;
    }
    let (lo, hi) = (me.lateral_m.min(lane), me.lateral_m.max(lane));
    !others.iter().any(|o| {
        let reach = half_l() + o.half_length;
        let clear = half_w() + o.half_width + LINE_CLEARANCE_M;
        let beside = o.lateral_m > lo - clear
            && o.lateral_m < hi + clear
            && within(o, me, -(reach + 0.25), reach + 0.25, 1.0);
        if beside {
            return true;
        }
        if !in_line(o, lane, LINE_CLEARANCE_M) {
            return false;
        }
        if o.ahead_m <= reach {
            // Level or behind: closing within the lane change.
            return within(o, me, -(reach + 1.0), reach, CHANGE_S);
        }
        let gap = o.ahead_m - reach;
        let ttc = if me.speed > o.speed {
            gap / (me.speed - o.speed)
        } else {
            f64::INFINITY
        };
        gap < HOLD_GAP_M + RETURN_GAP_M || ttc < TTC_S * caution * RETURN_TTC_SHARE
    })
}

/// Going back to the own line, the time to collision with a rider ahead
/// in it must be this much longer than the one that starts a pass.
pub const RETURN_TTC_SHARE: f64 = 1.5;
/// Going back to the own line, keep at least this much more than the
/// wheel gap to a rider ahead in it (m).
pub const RETURN_GAP_M: f64 = 4.0;

/// Whether someone rides alongside (within a bike length) closer to `lane`
/// than a rider's width plus [`RETURN_ROOM_M`], wherever they are across
/// the road: then a rider does not go back to its line yet.
fn alongside_near(lane: f64, me: &Me, others: &[Other]) -> bool {
    others.iter().any(|o| {
        let reach = half_l() + o.half_length;
        let near = half_w() + o.half_width + LINE_CLEARANCE_M + RETURN_ROOM_M;
        ((o.lateral_m - lane).abs() < near || (o.target_m - lane).abs() < near)
            && within(o, me, -(reach + 0.25), reach + 0.25, 1.0)
    })
}

/// The extra room beside the own line a rider needs free alongside before
/// going back to it (m; [`plan`]).
pub const RETURN_ROOM_M: f64 = 1.0;

/// Whether `o` can matter to [`plan`] for a rider at `speed` on a road of
/// `grip`: near enough ahead, or alongside within a change of line. The
/// plan among the others that do is the plan among everyone (with a metre
/// to spare), so a rider in a big field looks at a few of them only.
pub fn matters(o: &Other, speed: f64, grip: f64) -> bool {
    let k = caution(grip);
    let look = (LOOKAHEAD_S * speed).max(MIN_LOOKAHEAD_M) * k;
    // Going back to the own line looks this long ahead (`free_to_return`).
    let back = TTC_S * k * RETURN_TTC_SHARE * (speed - o.speed);
    let later = o.ahead_m + (o.speed - speed) * CHANGE_S;
    let reach = half_l() + o.half_length + 1.0;
    o.ahead_m.max(later) >= -(reach + 1.0) && o.ahead_m.min(later) <= look.max(back) + reach
}

/// One tick of autodrive avoidance for `me` among `others`.
pub fn plan(me: &Me, others: &[Other], overtake_left: bool, state: &mut AvoidState) -> Plan {
    let v = me.speed;
    let k = caution(me.grip);
    let ahead_m = (LOOKAHEAD_S * v).max(MIN_LOOKAHEAD_M) * k;
    // Near a barrier's gap no pass outside it (spec 18D / 18L): back to
    // the own line, which goes through it.
    if let (Some(g), Some(p)) = (me.gap, state.pass_m)
        && !g.allows(p)
    {
        state.pass_m = None;
    }
    let line = state.pass_m.unwrap_or(me.lane_m);
    // The nearest rider ahead in the line that needs a reaction.
    let blocker = others
        .iter()
        .filter(|o| {
            let reach = half_l() + o.half_length;
            o.ahead_m > 0.0
                && o.ahead_m < ahead_m + reach
                && ((o.lateral_m - line).abs() < half_w() + o.half_width + LINE_CLEARANCE_M
                    || (o.lateral_m - me.lateral_m).abs()
                        < half_w() + o.half_width + LINE_CLEARANCE_M)
        })
        .filter(|o| {
            let gap = o.ahead_m - (half_l() + o.half_length);
            let ttc = if v > o.speed {
                gap / (v - o.speed)
            } else {
                f64::INFINITY
            };
            ttc < TTC_S * k || gap < HOLD_GAP_M + 1.0
        })
        .min_by(|a, b| a.ahead_m.total_cmp(&b.ahead_m));
    let mut holding = false;
    match blocker {
        Some(b) => {
            let preferred = if overtake_left { -1.0 } else { 1.0 };
            let mut sides = vec![preferred];
            if me.road_width_m < NARROW_ROAD_M {
                sides.push(-preferred);
            }
            let shift = half_w() + b.half_width + PASS_CLEARANCE_M;
            // On a two-lane road a pass stays near the own half: at most
            // FAR_SIDE_M over the centreline (spec 5.2.1 *Riding line*).
            let far = me.road_width_m >= TWO_LANE_ROAD_M;
            let chosen = sides
                .into_iter()
                .map(|side| (side, b.lateral_m + side * shift))
                .filter(|(side, lane)| !far || side * lane <= FAR_SIDE_M)
                .map(|(_, lane)| lane)
                .filter(|lane| me.gap.is_none_or(|g| g.allows(*lane)))
                .find(|lane| free(*lane, me, others, ahead_m));
            match chosen {
                Some(lane) => state.pass_m = Some(lane),
                None => holding = true,
            }
        }
        None => {
            // Past: back to the own line when it is free and nobody rides
            // alongside near it (on either side: two riders leaving their
            // start places for the riding line at once, spec 5.2.1).
            if state.pass_m.is_some() && free_to_return(me.lane_m, me, others, k) {
                state.pass_m = None;
            }
        }
    }
    let mut target_m = state
        .pass_m
        .unwrap_or(me.lane_m)
        .clamp(-me.limit_m, me.limit_m);
    if let Some(g) = me.gap {
        // An offset from the line (autodrive's ← / →) eases into the gap
        // as the line does.
        target_m = g
            .gate
            .apply(g.distance, target_m)
            .clamp(-me.limit_m, me.limit_m);
    }
    // The virtual brake: never closer than the wheel gap to a rider ahead
    // in the way (where the rider is or steers to).
    let speed_cap = others
        .iter()
        .filter(|o| {
            let clear = half_w() + o.half_width + 0.15;
            o.ahead_m > 0.0
                && o.ahead_m < ahead_m
                && ((o.lateral_m - me.lateral_m).abs() < clear
                    || (holding && (o.lateral_m - target_m).abs() < clear))
        })
        .map(|o| {
            let gap = o.ahead_m - (half_l() + o.half_length);
            (o.speed + HOLD_GAIN / k * (gap - HOLD_GAP_M)).max(0.0)
        })
        .reduce(f64::min);
    Plan {
        target_m,
        speed_cap,
        holding,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me(lateral: f64, speed: f64) -> Me {
        Me {
            lateral_m: lateral,
            speed,
            lane_m: lateral,
            limit_m: 2.4,
            road_width_m: 6.0,
            grip: 1.0,
            gap: None,
        }
    }

    /// Realism plan O11: the plan among those who matter is the plan among
    /// everyone within 80 m.
    #[test]
    fn those_who_do_not_matter_change_no_plan() {
        let mut seed = 1u64;
        let mut next = |lo: f64, hi: f64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            lo + (hi - lo) * ((seed >> 33) as f64 / (1u64 << 31) as f64)
        };
        let (mut kept, mut all_n, mut passes, mut returns) = (0, 0, 0, 0);
        for _ in 0..40_000 {
            let n = next(1.0, 14.0) as usize;
            let all: Vec<Other> = (0..n)
                .map(|_| {
                    let (a, l) = (next(-80.0, 80.0), next(-2.4, 2.4));
                    if next(0.0, 1.0) < 0.1 {
                        Other::fallen(a, l)
                    } else {
                        Other::rider(a, l, next(-2.4, 2.4), next(-1.4, 20.0))
                    }
                })
                .collect();
            let me = Me {
                lane_m: next(-2.4, 2.4),
                grip: [1.0, 0.75, 0.3][next(0.0, 3.0) as usize],
                road_width_m: next(3.0, 8.0),
                ..me(next(-2.4, 2.4), next(0.0, 22.0))
            };
            let near: Vec<Other> = all
                .iter()
                .copied()
                .filter(|o| matters(o, me.speed, me.grip))
                .collect();
            let start = AvoidState {
                pass_m: (next(0.0, 1.0) < 0.5).then(|| next(-2.4, 2.4)),
            };
            let (mut a, mut b) = (start, start);
            assert_eq!(
                plan(&me, &all, true, &mut a),
                plan(&me, &near, true, &mut b),
                "{me:?} {all:?}"
            );
            assert_eq!(a, b);
            kept += near.len();
            all_n += all.len();
            passes += usize::from(a.pass_m.is_some() && a != start);
            returns += usize::from(a.pass_m.is_none() && start.pass_m.is_some());
        }
        assert!(kept * 3 < all_n * 2, "{kept} of {all_n}");
        assert!(passes > 1000 && returns > 1000, "{passes} {returns}");
    }

    /// On a wet road (S6's grip) autodrive reacts earlier and holds back
    /// more gently; a dry road plans exactly as before.
    #[test]
    fn a_wet_road_reacts_earlier() {
        // 3 m/s faster, 12 m ahead: 3.4 s – no move when dry (below 3 s
        // only), a move on a wet road (3 s / 0.75 = 4 s).
        let slow = Other::rider(12.0, 0.0, 0.0, 7.0);
        let mut st = AvoidState::default();
        assert_eq!(plan(&me(0.0, 10.0), &[slow], true, &mut st).target_m, 0.0);
        let wet = Me {
            grip: 0.75,
            ..me(0.0, 10.0)
        };
        let mut st = AvoidState::default();
        let p = plan(&wet, &[slow], true, &mut st);
        assert!((p.target_m + 0.9).abs() < 1e-9, "{p:?}");
        // Looking further ahead: a rider 50 m ahead in the line at 10 m/s
        // (40 m look-ahead dry, 100 m on ice) is braked for only on ice.
        let far = Other::rider(50.0, 0.0, 0.0, 9.0);
        let beside = Other::rider(0.0, -0.9, -0.9, 10.0);
        let mut st = AvoidState::default();
        let dry = plan(&me(0.0, 10.0), &[far, beside], true, &mut st);
        assert_eq!(dry.speed_cap, None, "{dry:?}");
        let ice = Me {
            grip: 0.4,
            ..me(0.0, 10.0)
        };
        let mut st = AvoidState::default();
        assert!(
            plan(&ice, &[far, beside], true, &mut st)
                .speed_cap
                .is_some()
        );
        // Holding back: a lower cap at the same gap (more room to brake),
        // the same speed at the wheel gap.
        let ahead = Other::rider(6.0, 0.0, 0.0, 7.0);
        let mut st = AvoidState::default();
        let d = plan(&me(0.0, 10.0), &[ahead, beside], true, &mut st);
        let mut st = AvoidState::default();
        let w = plan(&wet, &[ahead, beside], true, &mut st);
        assert!(w.speed_cap.unwrap() < d.speed_cap.unwrap(), "{d:?} {w:?}");
        assert_eq!(caution(1.0), 1.0);
        assert!((caution(0.5) - 2.0).abs() < 1e-12);
    }

    /// At a "Road closed" barrier (spec 18D / 18L) the gap in the middle
    /// takes one rider: no pass that would leave it – the rider holds the
    /// wheel gap instead – a pass under way ends, and an offset from the
    /// line eases into the gap.
    #[test]
    fn no_pass_out_of_a_barriers_gap() {
        let gate = ocw_world::closure_gates::PathGate {
            at: 100.0,
            gap: (-0.8, 0.8),
        };
        let at_gap = |lateral: f64| Me {
            lateral_m: lateral,
            lane_m: 0.3,
            limit_m: 2.9,
            road_width_m: 7.0,
            gap: Some(GapAhead {
                gate,
                distance: 95.0,
            }),
            ..me(0.3, 10.0)
        };
        let slow = Other::rider(8.0, 0.3, 0.3, 6.0);
        let mut st = AvoidState::default();
        let p = plan(&at_gap(0.3), &[slow], true, &mut st);
        assert!(p.holding && st.pass_m.is_none(), "{p:?}");
        assert!(p.speed_cap.is_some(), "{p:?}");
        assert!((p.target_m - 0.3).abs() < 1e-9);
        // Without the barrier the same rider passes on the left.
        let mut st = AvoidState::default();
        let free = Me {
            gap: None,
            ..at_gap(0.3)
        };
        assert!(plan(&free, &[slow], true, &mut st).target_m < -0.5);
        // A pass under way outside the gap ends.
        let mut st = AvoidState { pass_m: Some(-1.2) };
        let p = plan(&at_gap(-1.0), &[], true, &mut st);
        assert_eq!(st.pass_m, None);
        assert!((p.target_m - 0.3).abs() < 1e-9);
        // An offset from the line (here 1.5 m right) is held in the gap.
        let wide = Me {
            lane_m: 1.8,
            ..at_gap(1.8)
        };
        let p = plan(&wide, &[], true, &mut AvoidState::default());
        assert!((p.target_m - 0.3).abs() < 1e-9, "{p:?}");
    }

    #[test]
    fn a_free_road_needs_nothing() {
        let mut st = AvoidState::default();
        let p = plan(&me(0.0, 10.0), &[], true, &mut st);
        assert_eq!(p.target_m, 0.0);
        assert_eq!(p.speed_cap, None);
        assert!(!p.holding);
    }

    #[test]
    fn passes_on_the_regions_side() {
        // A slower rider 12 m ahead in the line: 3 m/s faster = 3.4 s …
        let slow = Other::rider(12.0, 0.0, 0.0, 7.0);
        let mut st = AvoidState::default();
        let p = plan(&me(0.0, 10.0), &[slow], true, &mut st);
        // … not yet below 3 s; at 10 m it is.
        assert_eq!(p.target_m, 0.0, "{p:?}");
        let slow = Other::rider(10.0, 0.0, 0.0, 7.0);
        let p = plan(&me(0.0, 10.0), &[slow], true, &mut st);
        assert!(
            (p.target_m + 0.9).abs() < 1e-9,
            "left in right-hand traffic: {p:?}"
        );
        // In a left-hand traffic region on the right.
        let mut st = AvoidState::default();
        let p = plan(&me(0.0, 10.0), &[slow], false, &mut st);
        assert!((p.target_m - 0.9).abs() < 1e-9, "{p:?}");
        // Past the rider, back to the own line.
        let behind = Other::rider(-6.0, 0.0, 0.0, 7.0);
        let p = plan(
            &Me {
                lateral_m: 0.9,
                ..me(0.0, 10.0)
            },
            &[behind],
            false,
            &mut st,
        );
        assert_eq!(p.target_m, 0.0, "{p:?}");
        assert_eq!(st.pass_m, None);
    }

    /// Back to the own line (spec 5.2.1 *Riding line*: bots leave their
    /// start places for the riding line this way): not while someone rides
    /// alongside near it on either side, but a rider following at the wheel
    /// gap or one riding the line ahead at the same pace does not keep the
    /// rider out of it.
    #[test]
    fn goes_back_to_its_line_when_nobody_is_alongside() {
        let me = Me {
            lateral_m: 2.6,
            lane_m: 1.75,
            limit_m: 2.9,
            road_width_m: 7.0,
            ..me(2.6, 8.0)
        };
        let back = |others: &[Other]| {
            let mut st = AvoidState { pass_m: Some(2.6) };
            plan(&me, others, true, &mut st);
            st.pass_m.is_none()
        };
        assert!(back(&[]));
        // A row neighbour level on the other side of the line: wait.
        assert!(!back(&[Other::rider(0.3, 0.2, 0.2, 8.0)]));
        // On the line beside: wait.
        assert!(!back(&[Other::rider(-1.0, 1.75, 1.75, 8.0)]));
        // A follower at the wheel gap, a rider on the line 20 m ahead at
        // the same pace: back.
        let follower = Other::rider(-(1.75 + HOLD_GAP_M), 2.6, 2.6, 8.0);
        let ahead = Other::rider(20.0, 1.75, 1.75, 8.0);
        assert!(back(&[follower, ahead]));
        // … but not 4 m behind a slower one there.
        assert!(!back(&[Other::rider(1.75 + 3.0, 1.75, 1.75, 6.0)]));
    }

    /// A pass on a two-lane road reaches at most 1 m over the centreline:
    /// passing a rider already left of it is refused (hold back).
    #[test]
    fn a_pass_stays_near_the_own_half() {
        let slow = Other::rider(6.0, 0.0, 0.0, 6.0);
        let mut st = AvoidState::default();
        let p = plan(&me(0.0, 9.0), &[slow], true, &mut st);
        assert!((p.target_m + 0.9).abs() < 1e-9, "{p:?}");
        let far = Other::rider(6.0, -0.5, -0.5, 6.0);
        let mut st = AvoidState::default();
        let p = plan(&me(-0.5, 9.0), &[far], true, &mut st);
        assert!(p.holding, "{p:?}");
    }

    #[test]
    fn holds_back_when_both_sides_are_blocked() {
        // Slow rider ahead; the passing line on the left is taken by a
        // rider beside, the road is wide (no passing on the right).
        let ahead = Other::rider(6.0, 0.0, 0.0, 7.0);
        let beside = Other::rider(0.0, -0.9, -0.9, 10.0);
        let mut st = AvoidState::default();
        let p = plan(&me(0.0, 10.0), &[ahead, beside], true, &mut st);
        assert!(p.holding, "{p:?}");
        assert_eq!(p.target_m, 0.0);
        // The cap: the speed of the one in front plus the gap beyond 0.5 m.
        let gap = 6.0 - 1.75;
        let cap = 7.0 + HOLD_GAIN * (gap - HOLD_GAP_M);
        assert!((p.speed_cap.unwrap() - cap).abs() < 1e-9, "{p:?}");
        // At the wheel gap: exactly the speed of the one in front.
        let close = Other::rider(1.75 + HOLD_GAP_M, 0.0, 0.0, 7.0);
        let p = plan(&me(0.0, 9.0), &[close, beside], true, &mut st);
        assert!((p.speed_cap.unwrap() - 7.0).abs() < 1e-9, "{p:?}");
        // On a narrow road the other side is tried.
        let narrow = Me {
            road_width_m: 4.0,
            limit_m: 1.4,
            ..me(0.0, 10.0)
        };
        let mut st = AvoidState::default();
        let p = plan(&narrow, &[ahead, beside], true, &mut st);
        assert!((p.target_m - 0.9).abs() < 1e-9 && !p.holding, "{p:?}");
    }

    #[test]
    fn never_cuts_across_a_rider_coming_from_behind() {
        // The left line is free ahead, but a fast rider comes up there
        // from 4 m behind: no move, hold back instead.
        let ahead = Other::rider(6.0, 0.0, 0.0, 7.0);
        let fast = Other::rider(-4.0, -0.9, -0.9, 12.0);
        let mut st = AvoidState::default();
        let p = plan(&me(0.0, 10.0), &[ahead, fast], true, &mut st);
        assert!(p.holding && p.target_m == 0.0, "{p:?}");
    }

    #[test]
    fn steers_round_a_fallen_bike() {
        let fallen = Other::fallen(9.0, 0.2);
        let mut st = AvoidState::default();
        let p = plan(&me(0.0, 6.0), &[fallen], true, &mut st);
        // Left of it: its half width 0.5, ours 0.25, 0.4 clear.
        assert!((p.target_m - (0.2 - 1.15)).abs() < 1e-9, "{p:?}");
        // Blocked everywhere: stops at the wheel gap behind it.
        let narrow = Me {
            limit_m: 0.3,
            road_width_m: 5.0,
            ..me(0.0, 6.0)
        };
        let mut st = AvoidState::default();
        let close = Other::fallen(1.775 + HOLD_GAP_M, 0.0);
        let p = plan(&narrow, &[close], true, &mut st);
        assert!(p.holding && p.speed_cap == Some(0.0), "{p:?}");
    }

    /// The virtual brake sheds speed at a hard stop's rate, not at once
    /// (spec 6.3, 2026-11-26): a rider level beside a hair ahead caps the
    /// speed 3.4 m/s lower; one tick takes 0.1 m/s of it.
    #[test]
    fn the_virtual_brake_sheds_speed_at_a_hard_stops_rate() {
        let me = Me {
            lateral_m: -0.07,
            speed: 7.07,
            lane_m: -0.07,
            limit_m: 2.0,
            road_width_m: 6.0,
            grip: 1.0,
            gap: None,
        };
        let beside = Other::rider(0.000_2, 0.43, 0.6, 7.07);
        let cap = plan(&me, &[beside], true, &mut AvoidState::default())
            .speed_cap
            .unwrap();
        assert!((cap - 3.695).abs() < 0.01, "{cap}");
        let dt = ocw_core::SIM_DT;
        let v = brake_to(me.speed, cap, dt);
        assert!(
            (me.speed - v - VIRTUAL_BRAKE_MPS2 * dt).abs() < 1e-12,
            "{v}"
        );
        // Held down to the cap, never below; under it nothing changes.
        let mut v = me.speed;
        for _ in 0..100 {
            v = brake_to(v, cap, dt);
        }
        assert_eq!(v, cap);
        assert_eq!(brake_to(3.0, cap, dt), 3.0);
    }
}
