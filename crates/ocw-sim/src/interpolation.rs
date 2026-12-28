//! The other riders between server snapshots (spec 6.3, 6.2.1 R1, R3).
//!
//! [`SnapshotBuffer`] keeps the received rider states by the snapshot's
//! **server tick**, not by when they arrived (6.2.1 R1): a snapshot that
//! arrives out of order is put in its place if it is still ahead of the
//! playback, a duplicate is ignored, one already behind the playback is
//! dropped. [`SnapshotBuffer::sample`] gives every rider at a playback
//! time in server ticks (from [`crate::playback::PlaybackClock`]):
//! interpolated between the two snapshots around it, or – when no newer
//! data has come (a loss, a late snapshot, an outage) – **extrapolated
//! along the rider's path** (6.2.1 R3, dead reckoning): the distance moves
//! on with the last speed and the acceleration of the last snapshots
//! (capped at [`MAX_ACCEL`]), the lateral offset and the heading keep
//! their last rate, damped to 0 over [`LATERAL_DAMP_S`]; after
//! [`GUESS_S`] of full guessing the speed eases to 0 over [`ROLL_OUT_S`]
//! (the rider rolls out, it never freezes in mid-pedal), and a rider
//! without data for [`NO_DATA_S`] stands and is marked as without data.

use std::collections::BTreeMap;

use ocw_core::{RiderId, SIM_DT};

use crate::physics::RiderState;

/// Snapshots kept (3.2 s at 10 Hz).
const MAX_SNAPSHOTS: usize = 32;

/// Full extrapolation for this long after the newest data (s; 6.2.1 Q4).
pub const GUESS_S: f64 = 1.0;
/// Then the guessed speed eases to 0 over this long (s).
pub const ROLL_OUT_S: f64 = 1.0;
/// A rider without data for this long is drawn standing, marked *no data*.
pub const NO_DATA_S: f64 = GUESS_S + ROLL_OUT_S;
/// The largest acceleration taken into a guess (m/s²).
pub const MAX_ACCEL: f64 = 1.0;
/// The lateral offset's and heading's rate fade to 0 over this long (s).
pub const LATERAL_DAMP_S: f64 = 0.3;
/// Snapshots carry distances in whole centimetres but speeds in mm/s
/// (6.2): a new snapshot's distance is taken as the last one moved on by
/// the sent speeds plus this share of the difference to the sent
/// distance, so the centimetre steps do not show as a speed that changes
/// at every snapshot (the finding of 11.4.2 S3: the others' drawn speed
/// 1 m/s² off the physics even on a LAN) …
pub const DISTANCE_GAIN: f64 = 0.15;
/// … while the difference is no more than this (m): a larger one (a
/// bump, a correction, a restart) is taken as it is.
pub const DISTANCE_NOISE_M: f64 = 0.03;
/// The lateral offset (also in whole centimetres, without a rate) is
/// eased the same way: this share of a change of at most
/// [`LATERAL_NOISE_M`] is taken, a larger one (a lane change) as it is.
pub const LATERAL_GAIN: f64 = 0.35;
pub const LATERAL_NOISE_M: f64 = 0.015;

/// How a rider may be guessed when its data stops.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Guess {
    /// Along its path, never beyond `max_distance` (the end of the known
    /// path, of a route that is not a loop).
    Extrapolate { max_distance: Option<f64> },
    /// Crashed, held, flying, restarting: its last state as it is.
    Hold,
}

/// One rider at the playback time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sampled {
    pub state: RiderState,
    /// How long beyond its newest data the rider is guessed (s; 0 when
    /// interpolated).
    pub guessed_s: f64,
}

impl Sampled {
    /// No data for [`NO_DATA_S`]: drawn standing, *no data* in the list.
    pub fn no_data(&self) -> bool {
        self.guessed_s >= NO_DATA_S
    }
}

/// What [`SnapshotBuffer::insert`] did with a snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inserted {
    /// The newest one.
    Newest,
    /// Older than the newest but still ahead of the playback: put in its
    /// place (a reordered datagram, 6.2.1 R1).
    InOrder,
    /// The same tick again.
    Duplicate,
    /// Behind the playback already: of no use.
    TooLate,
}

/// Rider states by server tick (see the module docs).
#[derive(Debug, Clone, Default)]
pub struct SnapshotBuffer {
    snapshots: BTreeMap<u64, BTreeMap<RiderId, RiderState>>,
    /// Riders kept although the newest snapshots lack them (spec 6.2.1
    /// T2: far riders come only every few snapshots of a split one; a
    /// compact client keeps a rider until it is told it left).
    keep: std::collections::BTreeSet<RiderId>,
}

impl SnapshotBuffer {
    /// Adds the states of the snapshot of `tick`; `playback_tick`: where
    /// the playback is now (an older snapshot is of no use).
    pub fn insert(
        &mut self,
        tick: u64,
        states: impl IntoIterator<Item = (RiderId, RiderState)>,
        playback_tick: f64,
    ) -> Inserted {
        if self.snapshots.contains_key(&tick) {
            return Inserted::Duplicate;
        }
        let newest = self.newest_tick();
        if newest.is_some_and(|n| tick < n) && (tick as f64) < playback_tick {
            return Inserted::TooLate;
        }
        let mut states: BTreeMap<RiderId, RiderState> = states.into_iter().collect();
        // The centimetre steps smoothed with the sent speeds (see
        // [`DISTANCE_GAIN`]); only for the newest, in order.
        if newest.is_none_or(|n| tick > n) {
            for (id, s) in states.iter_mut() {
                let Some((tp, p)) = self
                    .snapshots
                    .iter()
                    .rev()
                    .take(4)
                    .find_map(|(t, m)| m.get(id).map(|p| (*t, *p)))
                else {
                    continue;
                };
                let dt = (tick - tp) as f64 * SIM_DT;
                let moved = p.distance + (p.speed + s.speed) * 0.5 * dt;
                let off = s.distance - moved;
                if off.abs() <= DISTANCE_NOISE_M {
                    s.distance = moved + DISTANCE_GAIN * off;
                }
                let side = s.lateral_offset - p.lateral_offset;
                if side.abs() <= LATERAL_NOISE_M {
                    s.lateral_offset = p.lateral_offset + LATERAL_GAIN * side;
                }
            }
        }
        self.snapshots.insert(tick, states);
        while self.snapshots.len() > MAX_SNAPSHOTS {
            self.snapshots.pop_first();
        }
        if newest.is_none_or(|n| tick > n) {
            Inserted::Newest
        } else {
            Inserted::InOrder
        }
    }

    pub fn is_empty(&self) -> bool {
        self.snapshots.is_empty()
    }

    /// The riders kept although the newest snapshot lacks them (see
    /// [`Self::sample`]).
    pub fn set_keep(&mut self, keep: std::collections::BTreeSet<RiderId>) {
        self.keep = keep;
    }

    pub fn newest_tick(&self) -> Option<u64> {
        self.snapshots.last_key_value().map(|(t, _)| *t)
    }

    /// How far the newest snapshot lies ahead of `playback_tick` (s;
    /// negative when the buffer ran dry).
    pub fn depth_s(&self, playback_tick: f64) -> Option<f64> {
        Some((self.newest_tick()? as f64 - playback_tick) * SIM_DT)
    }

    /// Forgets where `id` was before the newest snapshot (a teleport, a
    /// restart at the start, spec 6.1 *Restart on a server*): the older
    /// snapshots get its newest place, so it is shown there at once
    /// instead of sliding there from the old one.
    pub fn forget_history(&mut self, id: RiderId) {
        let Some(newest) = self
            .snapshots
            .values()
            .next_back()
            .and_then(|s| s.get(&id).copied())
        else {
            return;
        };
        for states in self.snapshots.values_mut() {
            if let Some(s) = states.get_mut(&id) {
                *s = newest;
            }
        }
    }

    /// The riders at `playback_tick` (server ticks, fractional): those of
    /// the first snapshot at or after it (of the newest when it lies
    /// beyond every snapshot), and those of the newest snapshot that were
    /// there before the playback – riders who left go when the playback
    /// passes their last snapshot, new ones come with their first, and a
    /// reordered snapshot that lacks a rider does not hide it.
    pub fn sample(
        &self,
        playback_tick: f64,
        guess: impl Fn(RiderId) -> Guess,
    ) -> BTreeMap<RiderId, Sampled> {
        self.sample_list(playback_tick, guess).into_iter().collect()
    }

    /// [`Self::sample`] as a list, ordered by rider (the view asks for it
    /// every frame: one allocation instead of a tree's).
    pub fn sample_list(
        &self,
        playback_tick: f64,
        guess: impl Fn(RiderId) -> Guess,
    ) -> Vec<(RiderId, Sampled)> {
        let Some((_, newest)) = self.snapshots.last_key_value() else {
            return Vec::new();
        };
        let after = self
            .snapshots
            .iter()
            .find(|(t, _)| **t as f64 >= playback_tick)
            .map_or(newest, |(_, s)| s);
        let seen = |id: &RiderId| {
            self.snapshots
                .range(..=playback_tick.max(0.0).floor() as u64)
                .any(|(_, s)| s.contains_key(id))
        };
        let mut out = Vec::with_capacity(after.len().max(newest.len()) + self.keep.len());
        out.extend(
            after
                .keys()
                .filter_map(|id| Some((*id, self.sample_one(*id, playback_tick, &guess)?))),
        );
        let first = out.len();
        for id in newest.keys().chain(self.keep.iter()) {
            let has = |out: &[(RiderId, Sampled)]| {
                out[..first].binary_search_by_key(id, |r| r.0).is_ok()
                    || out[first..].iter().any(|r| r.0 == *id)
            };
            if !has(&out)
                && seen(id)
                && let Some(s) = self.sample_one(*id, playback_tick, &guess)
            {
                out.push((*id, s));
            }
        }
        if out.len() > first {
            out.sort_unstable_by_key(|r| r.0);
        }
        out
    }

    /// One rider at `playback_tick` (see [`Self::sample`]).
    pub fn sample_one(
        &self,
        id: RiderId,
        playback_tick: f64,
        guess: &impl Fn(RiderId) -> Guess,
    ) -> Option<Sampled> {
        let with = |(t, s): (&u64, &BTreeMap<RiderId, RiderState>)| s.get(&id).map(|st| (*t, *st));
        let mut before = self
            .snapshots
            .iter()
            .rev()
            .filter(|(t, _)| **t as f64 <= playback_tick)
            .filter_map(with);
        let a = before.next();
        let b = self
            .snapshots
            .iter()
            .filter(|(t, _)| **t as f64 > playback_tick)
            .find_map(with);
        let state = match (a, b) {
            (Some((ta, sa)), Some((tb, sb))) => {
                let span = (tb - ta) as f64;
                let t = ((playback_tick - ta as f64) / span).clamp(0.0, 1.0);
                lerp(&sa, &sb, t, span * SIM_DT)
            }
            (None, Some((_, sb))) => sb,
            (Some((ta, sa)), None) => {
                let ahead = (playback_tick - ta as f64) * SIM_DT;
                if ahead <= 0.0 {
                    sa
                } else {
                    let prev = before.next().map(|(t, s)| ((ta - t) as f64 * SIM_DT, s));
                    return Some(Sampled {
                        state: match guess(id) {
                            Guess::Hold => sa,
                            Guess::Extrapolate { max_distance } => {
                                extrapolate(&sa, prev.as_ref(), ahead, max_distance)
                            }
                        },
                        guessed_s: ahead,
                    });
                }
            }
            (None, None) => return None,
        };
        Some(Sampled {
            state,
            guessed_s: 0.0,
        })
    }
}

/// Between two states `span_s` apart, at the share `t`: the speed
/// linear, the distance its integral (what was ridden at those speeds)
/// plus a linear share of what the two places say beyond it – so the drawn
/// speed follows the sent speeds instead of stepping with the distances'
/// centimetres.
fn lerp(a: &RiderState, b: &RiderState, t: f64, span_s: f64) -> RiderState {
    let tau = t * span_s;
    let ridden = a.speed * tau + (b.speed - a.speed) * tau * tau / (2.0 * span_s.max(1e-9));
    let rest = (b.distance - a.distance) - (a.speed + b.speed) * 0.5 * span_s;
    RiderState {
        distance: a.distance + ridden + rest * t,
        speed: a.speed + (b.speed - a.speed) * t,
        lateral_offset: a.lateral_offset + (b.lateral_offset - a.lateral_offset) * t,
        heading: a.heading + (b.heading - a.heading) * t,
        turn_curvature: a.turn_curvature + (b.turn_curvature - a.turn_curvature) * t,
    }
}

/// A rate that fades linearly to 0 over [`LATERAL_DAMP_S`]: what it adds
/// in `t` seconds.
fn faded(rate: f64, t: f64) -> f64 {
    let t = t.min(LATERAL_DAMP_S);
    rate * (t - t * t / (2.0 * LATERAL_DAMP_S))
}

/// Where a rider is `t` seconds after its newest state `a` (6.2.1 R3);
/// `prev`: the state before it and how much earlier (s).
pub fn extrapolate(
    a: &RiderState,
    prev: Option<&(f64, RiderState)>,
    t: f64,
    max_distance: Option<f64>,
) -> RiderState {
    let (accel, lat_rate, head_rate) = match prev {
        Some((dt, p)) if *dt > 1e-6 => (
            ((a.speed - p.speed) / dt).clamp(-MAX_ACCEL, MAX_ACCEL),
            (a.lateral_offset - p.lateral_offset) / dt,
            (a.heading - p.heading) / dt,
        ),
        _ => (0.0, 0.0, 0.0),
    };
    let v0 = a.speed.max(0.0);
    // Full guessing with the capped acceleration, never below 0.
    let run = |t: f64| -> (f64, f64) {
        if accel < 0.0 {
            let stop = v0 / -accel;
            let t = t.min(stop);
            (v0 * t + 0.5 * accel * t * t, (v0 + accel * t).max(0.0))
        } else {
            (v0 * t + 0.5 * accel * t * t, v0 + accel * t)
        }
    };
    let (mut ds, mut v) = run(t.min(GUESS_S));
    if t > GUESS_S {
        // The roll-out: the speed eases to 0 (smoothstep), the
        // acceleration continuous at both ends.
        let u = ((t - GUESS_S) / ROLL_OUT_S).min(1.0);
        ds += v * ROLL_OUT_S * (u - u * u * u + 0.5 * u * u * u * u);
        v *= 1.0 - 3.0 * u * u + 2.0 * u * u * u;
    }
    let mut distance = a.distance + ds;
    if let Some(max) = max_distance
        && distance >= max
    {
        distance = max.max(a.distance);
        v = 0.0;
    }
    RiderState {
        distance,
        speed: v,
        lateral_offset: a.lateral_offset + faded(lat_rate, t),
        heading: a.heading + faded(head_rate, t),
        turn_curvature: a.turn_curvature,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(distance: f64) -> RiderState {
        RiderState {
            distance,
            speed: 10.0,
            lateral_offset: 0.0,
            ..Default::default()
        }
    }

    fn go(_: RiderId) -> Guess {
        Guess::Extrapolate { max_distance: None }
    }

    fn at(b: &SnapshotBuffer, tick: f64, id: u32) -> f64 {
        b.sample(tick, go)[&RiderId(id)].state.distance
    }

    #[test]
    fn interpolates_between_snapshots() {
        let mut b = SnapshotBuffer::default();
        b.insert(50, [(RiderId(1), st(10.0))], 0.0);
        b.insert(55, [(RiderId(1), st(11.0))], 0.0);
        assert!((at(&b, 52.5, 1) - 10.5).abs() < 1e-9);
        assert_eq!(b.sample(52.5, go)[&RiderId(1)].guessed_s, 0.0);
    }

    #[test]
    fn new_riders_come_with_their_first_snapshot() {
        let mut b = SnapshotBuffer::default();
        assert!(b.sample(0.0, go).is_empty());
        b.insert(50, [(RiderId(1), st(10.0))], 0.0);
        b.insert(55, [(RiderId(1), st(11.0)), (RiderId(2), st(3.0))], 0.0);
        assert_eq!(at(&b, 52.5, 2), 3.0);
        assert!(!b.sample(50.0, go).contains_key(&RiderId(2)));
    }

    #[test]
    fn riders_missing_from_newer_snapshot_disappear() {
        let mut b = SnapshotBuffer::default();
        b.insert(50, [(RiderId(1), st(10.0)), (RiderId(2), st(5.0))], 0.0);
        b.insert(55, [(RiderId(1), st(11.0))], 0.0);
        let s = b.sample(52.5, go);
        assert!(s.contains_key(&RiderId(1)));
        assert!(!s.contains_key(&RiderId(2)));
    }

    #[test]
    fn buffer_is_bounded_and_keeps_newest() {
        let mut b = SnapshotBuffer::default();
        for i in 0..(MAX_SNAPSHOTS * 3) as u64 {
            b.insert(i * 5, [(RiderId(1), st(i as f64))], 0.0);
        }
        assert_eq!(b.snapshots.len(), MAX_SNAPSHOTS);
        let newest = (MAX_SNAPSHOTS * 3 - 1) as f64;
        assert_eq!(b.newest_tick(), Some((MAX_SNAPSHOTS as u64 * 3 - 1) * 5));
        // Older than the buffer: the oldest kept, never panics.
        assert!(at(&b, 0.0, 1) <= newest);
    }

    /// 6.2.1 R1: snapshot 55 comes after 60 (a reordered datagram) – put
    /// in its place, the rider passes it; a duplicate is ignored; one
    /// behind the playback is dropped.
    #[test]
    fn a_reordered_snapshot_is_put_in_its_place() {
        let mut b = SnapshotBuffer::default();
        assert_eq!(
            b.insert(50, [(RiderId(1), st(10.0))], 40.0),
            Inserted::Newest
        );
        assert_eq!(
            b.insert(60, [(RiderId(1), st(12.0))], 41.0),
            Inserted::Newest
        );
        // Before 55 came: a straight line between 50 and 60.
        assert!((at(&b, 55.0, 1) - 11.0).abs() < 1e-9);
        // A reordered snapshot without the rider does not hide it.
        let mut c = b.clone();
        c.insert(57, [], 42.0);
        assert!((c.sample(57.0, go)[&RiderId(1)].state.distance - 11.4).abs() < 1e-9);
        // 55 says the rider was at 11.5 then.
        assert_eq!(
            b.insert(55, [(RiderId(1), st(11.5))], 42.0),
            Inserted::InOrder
        );
        assert!((at(&b, 55.0, 1) - 11.5).abs() < 1e-9);
        assert!((at(&b, 52.5, 1) - 10.75).abs() < 1e-9);
        assert_eq!(
            b.insert(55, [(RiderId(1), st(99.0))], 42.0),
            Inserted::Duplicate
        );
        assert!((at(&b, 55.0, 1) - 11.5).abs() < 1e-9);
        // 45 comes when the playback is at 52: too late, not taken.
        assert_eq!(
            b.insert(45, [(RiderId(1), st(0.0))], 52.0),
            Inserted::TooLate
        );
        assert_eq!(b.snapshots.len(), 3);
    }

    /// A rider who jumped (a restart at the start, spec 6.1) is shown at
    /// the new place at once – nowhere between the two places – and the
    /// others still interpolate.
    #[test]
    fn a_forgotten_history_is_a_teleport() {
        let mut b = SnapshotBuffer::default();
        b.insert(50, [(RiderId(1), st(5000.0)), (RiderId(2), st(100.0))], 0.0);
        b.insert(55, [(RiderId(1), st(5001.0)), (RiderId(2), st(101.0))], 0.0);
        b.insert(60, [(RiderId(1), st(3.0)), (RiderId(2), st(102.0))], 0.0);
        assert!(at(&b, 57.5, 1) > 2000.0, "slides");
        b.forget_history(RiderId(1));
        for t in [50.0, 52.5, 57.5, 60.0] {
            assert_eq!(at(&b, t, 1), 3.0, "at {t}");
        }
        assert!((at(&b, 57.5, 2) - 101.5).abs() < 1e-9);
        // An unknown rider, an empty buffer: nothing happens.
        b.forget_history(RiderId(9));
        SnapshotBuffer::default().forget_history(RiderId(1));
    }

    /// 6.2.1 R3: beyond the newest snapshot the rider rides on at its
    /// speed (it used to stop), with its acceleration capped at 1 m/s².
    #[test]
    fn a_dry_buffer_extrapolates_along_the_path() {
        let mut b = SnapshotBuffer::default();
        let v = 40.0 / 3.6;
        let s = |d: f64, v: f64| RiderState {
            distance: d,
            speed: v,
            ..Default::default()
        };
        b.insert(50, [(RiderId(1), s(100.0, v))], 0.0);
        b.insert(55, [(RiderId(1), s(100.0 + v * 0.1, v))], 0.0);
        // 3 snapshots lost: 0.3 s beyond the newest.
        let got = b.sample(70.0, go)[&RiderId(1)];
        assert!(
            (got.state.distance - (100.0 + v * 0.4)).abs() < 1e-9,
            "{got:?}"
        );
        assert!((got.guessed_s - 0.3).abs() < 1e-9);
        // A sprint: +3 m/s in 0.1 s is taken as +1 m/s² only.
        b.insert(60, [(RiderId(1), s(200.0, v + 3.0))], 0.0);
        let got = b.sample(70.0, go)[&RiderId(1)].state;
        assert!((got.distance - (200.0 + (v + 3.0) * 0.2 + 0.5 * 0.04)).abs() < 1e-9);
        assert!((got.speed - (v + 3.0 + 0.2)).abs() < 1e-9);
    }

    /// 6.2.1 Q4 (b): 1 s of full guessing, then a roll-out to a stand over
    /// the next second, *no data* after 2 s; the speed never steps.
    #[test]
    fn the_guess_rolls_out_after_one_second() {
        let a = RiderState {
            distance: 0.0,
            speed: 10.0,
            ..Default::default()
        };
        let x = |t: f64| extrapolate(&a, None, t, None);
        assert!((x(1.0).distance - 10.0).abs() < 1e-9);
        assert!((x(1.0).speed - 10.0).abs() < 1e-9);
        // Halfway through the roll-out: half the speed.
        assert!((x(1.5).speed - 5.0).abs() < 1e-9);
        // At a stand after 2 s, 5 m rolled out; nothing more afterwards.
        assert!(x(2.0).speed.abs() < 1e-9);
        assert!((x(2.0).distance - 15.0).abs() < 1e-9);
        assert!((x(5.0).distance - 15.0).abs() < 1e-9);
        // Smooth: no step in speed in any 10 ms.
        let mut last = x(0.0);
        for i in 1..=300 {
            let now = x(f64::from(i) * 0.01);
            assert!((now.speed - last.speed).abs() < 0.2, "at {i}");
            assert!(now.distance >= last.distance);
            last = now;
        }
        let mut b = SnapshotBuffer::default();
        b.insert(50, [(RiderId(1), a)], 0.0);
        assert!(!b.sample(149.0, go)[&RiderId(1)].no_data());
        assert!(b.sample(150.0, go)[&RiderId(1)].no_data());
    }

    /// Braking: the speed never goes below 0; a held rider (crashed,
    /// flying) is not guessed; the end of the known path is never passed.
    #[test]
    fn guesses_stop_at_zero_at_holds_and_at_the_path_end() {
        let p = (
            0.1,
            RiderState {
                distance: 0.0,
                speed: 2.0,
                ..Default::default()
            },
        );
        let a = RiderState {
            distance: 0.2,
            speed: 1.5,
            ..Default::default()
        };
        // −5 m/s² capped to −1: 0.5 m/s slower after 0.5 s.
        let x = extrapolate(&a, Some(&p), 0.5, None);
        assert!((x.speed - 1.0).abs() < 1e-9);
        // Slower already: stands after 0.5 s, 0.125 m on, never backwards.
        let slow = RiderState { speed: 0.5, ..a };
        let p = (0.1, RiderState { speed: 1.0, ..p.1 });
        let x = extrapolate(&slow, Some(&p), 0.9, None);
        assert!(
            x.speed.abs() < 1e-9 && (x.distance - (0.2 + 0.125)).abs() < 1e-9,
            "{x:?}"
        );
        let x = extrapolate(&a, Some(&p), 1.0, Some(0.5));
        assert_eq!((x.distance, x.speed), (0.5, 0.0));
        let mut b = SnapshotBuffer::default();
        b.insert(50, [(RiderId(1), a)], 0.0);
        let held = b.sample_one(RiderId(1), 80.0, &|_| Guess::Hold).unwrap();
        assert_eq!(held.state, a);
        assert!((held.guessed_s - 0.6).abs() < 1e-9);
    }

    /// The lateral offset and the heading keep their rate, fading to 0
    /// over 0.3 s (a rider keeps its line).
    #[test]
    fn the_line_keeps_its_rate_and_fades() {
        let p = (
            0.1,
            RiderState {
                lateral_offset: 0.0,
                heading: 0.0,
                speed: 10.0,
                ..Default::default()
            },
        );
        let a = RiderState {
            distance: 1.0,
            lateral_offset: 0.1,
            heading: 0.01,
            speed: 10.0,
            ..Default::default()
        };
        let x = extrapolate(&a, Some(&p), 0.3, None);
        assert!((x.lateral_offset - (0.1 + 1.0 * 0.15)).abs() < 1e-9);
        assert!((x.heading - (0.01 + 0.1 * 0.15)).abs() < 1e-9);
        assert_eq!(
            extrapolate(&a, Some(&p), 3.0, None).lateral_offset,
            x.lateral_offset
        );
    }
}
