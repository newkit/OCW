//! Interpolation of other riders between server snapshots (spec §6.3).

use std::collections::{BTreeMap, VecDeque};

use ocw_core::RiderId;

use crate::physics::RiderState;

const MAX_SNAPSHOTS: usize = 32;

/// Buffers received snapshots and returns rider states at a render time that
/// lies slightly in the past (the interpolation delay).
#[derive(Debug, Clone, Default)]
pub struct SnapshotBuffer {
    /// (receive time in seconds, states)
    snapshots: VecDeque<(f64, BTreeMap<RiderId, RiderState>)>,
}

impl SnapshotBuffer {
    pub fn push(&mut self, time_s: f64, states: impl IntoIterator<Item = (RiderId, RiderState)>) {
        self.snapshots
            .push_back((time_s, states.into_iter().collect()));
        while self.snapshots.len() > MAX_SNAPSHOTS {
            self.snapshots.pop_front();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.snapshots.is_empty()
    }

    /// Forgets where `id` was before the newest snapshot (a teleport, a
    /// restart at the start, spec 6.1 *Restart on a server*): the older
    /// snapshots get its newest place, so it is shown there at once
    /// instead of sliding there from the old one.
    pub fn forget_history(&mut self, id: RiderId) {
        let Some(newest) = self.snapshots.back().and_then(|(_, s)| s.get(&id).copied()) else {
            return;
        };
        let n = self.snapshots.len();
        for (_, states) in self.snapshots.iter_mut().take(n - 1) {
            if let Some(s) = states.get_mut(&id) {
                *s = newest;
            }
        }
    }

    /// Rider states at `render_time_s`. Riders present in both surrounding
    /// snapshots are interpolated; otherwise the newest known state is used.
    pub fn sample(&self, render_time_s: f64) -> BTreeMap<RiderId, RiderState> {
        let Some((_, newest)) = self.snapshots.back() else {
            return BTreeMap::new();
        };
        let later = self.snapshots.iter().position(|(t, _)| *t >= render_time_s);
        let (a, b) = match later {
            Some(0) | None => return newest.clone(),
            Some(i) => (&self.snapshots[i - 1], &self.snapshots[i]),
        };
        let span = b.0 - a.0;
        let t = if span > 0.0 {
            ((render_time_s - a.0) / span).clamp(0.0, 1.0)
        } else {
            1.0
        };
        b.1.iter()
            .map(|(id, sb)| {
                let s = match a.1.get(id) {
                    Some(sa) => RiderState {
                        distance: sa.distance + (sb.distance - sa.distance) * t,
                        speed: sa.speed + (sb.speed - sa.speed) * t,
                        lateral_offset: sa.lateral_offset
                            + (sb.lateral_offset - sa.lateral_offset) * t,
                        heading: sa.heading + (sb.heading - sa.heading) * t,
                        turn_curvature: sa.turn_curvature
                            + (sb.turn_curvature - sa.turn_curvature) * t,
                    },
                    None => *sb,
                };
                (*id, s)
            })
            .collect()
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

    #[test]
    fn interpolates_between_snapshots() {
        let mut b = SnapshotBuffer::default();
        b.push(1.0, [(RiderId(1), st(10.0))]);
        b.push(1.1, [(RiderId(1), st(11.0))]);
        let s = b.sample(1.05);
        assert!((s[&RiderId(1)].distance - 10.5).abs() < 1e-9);
    }

    #[test]
    fn uses_newest_outside_range_and_for_new_riders() {
        let mut b = SnapshotBuffer::default();
        assert!(b.sample(0.0).is_empty());
        b.push(1.0, [(RiderId(1), st(10.0))]);
        b.push(1.1, [(RiderId(1), st(11.0)), (RiderId(2), st(3.0))]);
        assert_eq!(b.sample(5.0)[&RiderId(1)].distance, 11.0);
        assert_eq!(b.sample(1.05)[&RiderId(2)].distance, 3.0);
    }

    #[test]
    fn riders_missing_from_newer_snapshot_disappear() {
        let mut b = SnapshotBuffer::default();
        b.push(1.0, [(RiderId(1), st(10.0)), (RiderId(2), st(5.0))]);
        b.push(1.1, [(RiderId(1), st(11.0))]);
        let s = b.sample(1.05);
        assert!(s.contains_key(&RiderId(1)));
        assert!(!s.contains_key(&RiderId(2)));
    }

    #[test]
    fn buffer_is_bounded_and_keeps_newest() {
        let mut b = SnapshotBuffer::default();
        for i in 0..(MAX_SNAPSHOTS * 3) {
            b.push(i as f64 * 0.1, [(RiderId(1), st(i as f64))]);
        }
        assert_eq!(b.snapshots.len(), MAX_SNAPSHOTS);
        let newest = (MAX_SNAPSHOTS * 3 - 1) as f64;
        assert_eq!(b.sample(1e9)[&RiderId(1)].distance, newest);
        // Older than the buffer: falls back to the newest state, never panics.
        assert_eq!(b.sample(0.0)[&RiderId(1)].distance, newest);
    }

    /// A rider who jumped (a restart at the start, spec 6.1) is shown at
    /// the new place at once – nowhere between the two places – and the
    /// others still interpolate.
    #[test]
    fn a_forgotten_history_is_a_teleport() {
        let mut b = SnapshotBuffer::default();
        b.push(1.0, [(RiderId(1), st(5000.0)), (RiderId(2), st(100.0))]);
        b.push(1.1, [(RiderId(1), st(5001.0)), (RiderId(2), st(101.0))]);
        b.push(1.2, [(RiderId(1), st(3.0)), (RiderId(2), st(102.0))]);
        assert!(b.sample(1.15)[&RiderId(1)].distance > 2000.0, "slides");
        b.forget_history(RiderId(1));
        for t in [1.0, 1.05, 1.15, 1.2, 2.0] {
            let s = b.sample(t);
            assert_eq!(s[&RiderId(1)].distance, 3.0, "at {t}");
        }
        assert!((b.sample(1.15)[&RiderId(2)].distance - 101.5).abs() < 1e-9);
        // An unknown rider, an empty buffer: nothing happens.
        b.forget_history(RiderId(9));
        SnapshotBuffer::default().forget_history(RiderId(1));
    }

    #[test]
    fn identical_timestamps_do_not_divide_by_zero() {
        let mut b = SnapshotBuffer::default();
        b.push(1.0, [(RiderId(1), st(10.0))]);
        b.push(1.0, [(RiderId(1), st(12.0))]);
        // The newest snapshot wins; no NaN from a zero time span.
        assert_eq!(b.sample(1.0)[&RiderId(1)].distance, 12.0);
        b.push(1.0, [(RiderId(1), st(13.0))]);
        assert!(b.sample(0.99)[&RiderId(1)].distance.is_finite());
    }
}
