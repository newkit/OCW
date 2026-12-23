//! Blending real data into what is drawn (spec 6.2.1 R4, R5).
//!
//! When a snapshot disagrees with what a rider was drawn at (the guess of
//! [`crate::interpolation`] after a loss, a reordered snapshot that
//! changes the path between two others), the rider is not moved there:
//! it keeps a **visual offset** (drawn minus true) that decays like a
//! **critically damped spring** – `e(t) = (e₀ + (v₀ + e₀/τ)·t)·e^(−t/τ)`,
//! the velocity continuous, no overshoot – with a **cap on the correction
//! speed**: the spring's time constant is stretched until its fastest
//! change stays below the cap. Along the path τ = 100 ms and the cap
//! max(1 m/s, 25 % of the rider's speed); across (the lateral offset)
//! τ = 150 ms and at most 1 m/s; the heading τ = 150 ms.
//!
//! The offset is a closed form of time (no state per frame), so the view
//! is drawn from `&self` at any time; [`OffsetBlend::add`] starts a new
//! spring from where the old one is (offset and its rate).
//!
//! **R5 – a hard snap** is right for designed jumps (restarts, path
//! resets, teleports, world switches, rejoins; the caller forgets the
//! offset there) and for an error the cap would need more than about a
//! second for: [`snap_threshold_m`].

/// Along the path: the spring's time constant (s).
pub const ALONG_TAU_S: f64 = 0.10;
/// Across and the heading (s).
pub const LATERAL_TAU_S: f64 = 0.15;
/// The lateral correction speed's cap (m/s).
pub const LATERAL_CAP_MPS: f64 = 1.0;
/// The correction speed's floor along the path (m/s) …
pub const ALONG_CAP_MIN_MPS: f64 = 1.0;
/// … and its share of the rider's speed.
pub const ALONG_CAP_SHARE: f64 = 0.25;
/// The largest error ever blended (m): above it always a snap.
pub const MAX_BLEND_M: f64 = 10.0;
/// The smallest snap threshold (m; a slow rider).
pub const MIN_SNAP_M: f64 = 1.5;
/// The time the cap may need to remove an error before it is a snap (s).
pub const SNAP_AFTER_S: f64 = 1.1;

/// The own rider (spec 6.2.1 O4: under the camera, tighter than the
/// others'): the spring's time constant (s) …
pub const OWN_TAU_S: f64 = 0.15;
/// … the correction speed's floor (m/s) and share of the own speed …
pub const OWN_CAP_MIN_MPS: f64 = 0.3;
pub const OWN_CAP_SHARE: f64 = 0.10;
/// … the tolerance band: an offset below this along (m) …
pub const OWN_BAND_ALONG_M: f64 = 0.03;
/// … and across (m) decays slowly, over about a second (nobody sees it;
/// no 10 Hz shimmer) …
pub const OWN_BAND_LATERAL_M: f64 = 0.02;
pub const OWN_BAND_TAU_S: f64 = 0.33;
/// … and an error the cap cannot remove within this time (s) is a snap,
/// at least [`OWN_MIN_SNAP_M`], at most [`OWN_MAX_BLEND_M`] (the old snap
/// threshold).
pub const OWN_SNAP_AFTER_S: f64 = 1.0;
pub const OWN_MIN_SNAP_M: f64 = 0.5;
pub const OWN_MAX_BLEND_M: f64 = 5.0;

/// After a drop (spec 6.2.1 *The group rides on in a drop*) everybody may
/// be metres from where the client rode them on to: until this long after
/// the server is heard again (s), and until the offset is under
/// [`WIDE_END_M`], errors up to [`WIDE_MAX_BLEND_M`] are blended instead
/// of drawn at once …
pub const WIDE_S: f64 = 3.0;
pub const WIDE_END_M: f64 = 0.25;
pub const WIDE_MAX_BLEND_M: f64 = 40.0;
/// … the own rider's by at most this share of its speed (the others' by
/// [`ALONG_CAP_SHARE`] as always): nobody is drawn riding backwards.
pub const OWN_WIDE_CAP_SHARE: f64 = 0.15;
/// The correction's floor for a rider drawn ahead of its place (m/s): a
/// standing rider does not visibly roll back.
pub const WIDE_BACK_MIN_MPS: f64 = 0.05;

/// The correction speed's cap after a drop at `speed` for a rider drawn
/// `off_m` from its place (positive: ahead of it); `share` of the speed.
pub fn wide_cap(speed: f64, off_m: f64, share: f64) -> f64 {
    let floor = if off_m > 0.0 {
        WIDE_BACK_MIN_MPS
    } else {
        ALONG_CAP_MIN_MPS
    };
    (share * speed.abs()).max(floor)
}

/// The own rider's correction speed cap at `speed` (m/s).
pub fn own_cap(speed: f64) -> f64 {
    (OWN_CAP_SHARE * speed.abs()).max(OWN_CAP_MIN_MPS)
}

/// An own error along the path above this (m) is drawn at once: ~1.1 m
/// at 40 km/h, 0.5 m when slow, never more than 5 m.
pub fn own_snap_threshold_m(speed: f64) -> f64 {
    (own_cap(speed) * OWN_SNAP_AFTER_S).clamp(OWN_MIN_SNAP_M, OWN_MAX_BLEND_M)
}

/// The correction speed's cap along the path at `speed` (m/s).
pub fn along_cap(speed: f64) -> f64 {
    (ALONG_CAP_SHARE * speed.abs()).max(ALONG_CAP_MIN_MPS)
}

/// An error along the path above this (m) is drawn at once (R5): ~3 m at
/// 40 km/h, 1.5 m when slow, never more than 10 m.
pub fn snap_threshold_m(speed: f64) -> f64 {
    (along_cap(speed) * SNAP_AFTER_S).clamp(MIN_SNAP_M, MAX_BLEND_M)
}

/// The fastest change of a critically damped spring from `e0` at rest is
/// `e0 / (τ·e)` (at t = τ).
const PEAK: f64 = 1.0 / std::f64::consts::E;

/// One decaying offset (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct OffsetBlend {
    t0: f64,
    e0: f64,
    v0: f64,
    tau: f64,
}

impl OffsetBlend {
    /// The offset and its rate at `t` (s).
    pub fn at(&self, t: f64) -> (f64, f64) {
        if self.tau <= 0.0 {
            return (0.0, 0.0);
        }
        let dt = (t - self.t0).max(0.0);
        let w = 1.0 / self.tau;
        let k = self.v0 + w * self.e0;
        let decay = (-w * dt).exp();
        let e = (self.e0 + k * dt) * decay;
        let v = (k - w * (self.e0 + k * dt)) * decay;
        (e, v)
    }

    pub fn offset(&self, t: f64) -> f64 {
        self.at(t).0
    }

    /// Adds `delta` to the offset at `t`: a new spring with time constant
    /// `tau` (stretched so the correction never runs faster than `cap`)
    /// from the offset and rate at `t`.
    pub fn add(&mut self, t: f64, delta: f64, tau: f64, cap: f64) {
        self.add_with_rate(t, delta, 0.0, tau, cap);
    }

    /// The same, and `delta_rate` added to the offset's rate: the drawn
    /// speed stays continuous where the true one changed with the data
    /// (the rate is still kept within `cap`).
    pub fn add_with_rate(&mut self, t: f64, delta: f64, delta_rate: f64, tau: f64, cap: f64) {
        let (e, v) = self.at(t);
        let e0 = e + delta;
        let v = v + delta_rate;
        if e0.abs() < 1e-6 && v.abs() < 1e-6 {
            *self = Self::default();
            return;
        }
        let v0 = v.clamp(-cap, cap);
        let tau = tau.max(e0.abs() * PEAK / cap.max(1e-6));
        *self = Self { t0: t, e0, v0, tau };
    }

    /// Gone (a snap, a designed jump).
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Whether anything is left at `t` (below 1 mm and 1 mm/s counts as
    /// nothing).
    pub fn active(&self, t: f64) -> bool {
        let (e, v) = self.at(t);
        self.tau > 0.0 && (e.abs() > 1e-3 || v.abs() > 1e-3)
    }
}

/// A rider's visual offset: along the path, across, and the heading.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VisualOffset {
    pub along: OffsetBlend,
    pub lateral: OffsetBlend,
    pub heading: OffsetBlend,
    /// Opened wide after a drop until then (s; [`WIDE_S`]).
    wide_until: Option<f64>,
}

/// What [`VisualOffset::correct`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Correction {
    Blended,
    Snapped,
}

impl VisualOffset {
    /// The server is heard again at `t` after a drop: larger errors are
    /// blended for a while ([`WIDE_S`]).
    pub fn open_wide(&mut self, t: f64) {
        self.wide_until = Some(t + WIDE_S);
    }

    /// Still wide at `t` (see [`WIDE_S`]).
    pub fn wide(&self, t: f64) -> bool {
        self.wide_until
            .is_some_and(|u| t < u || self.along.offset(t).abs() > WIDE_END_M)
    }

    /// The drawn place moved by (`along`, `lateral`, `heading`) at `t`
    /// although the rider did not (old guess minus new truth): blended
    /// away, or a snap above [`snap_threshold_m`] at `speed`.
    /// `delta` = (along, lateral, heading), `rate`: how much faster the
    /// old guess moved than the new truth (kept, so the drawn velocity
    /// does not step).
    pub fn correct(&mut self, t: f64, delta: [f64; 3], rate: [f64; 3], speed: f64) -> Correction {
        let total = self.along.offset(t) + delta[0];
        let (most, cap) = if self.wide(t) {
            (WIDE_MAX_BLEND_M, wide_cap(speed, total, ALONG_CAP_SHARE))
        } else {
            (snap_threshold_m(speed), along_cap(speed))
        };
        if total.abs() > most {
            self.clear();
            return Correction::Snapped;
        }
        self.along
            .add_with_rate(t, delta[0], rate[0], ALONG_TAU_S, cap);
        self.lateral
            .add_with_rate(t, delta[1], rate[1], LATERAL_TAU_S, LATERAL_CAP_MPS);
        self.heading
            .add_with_rate(t, delta[2], rate[2], LATERAL_TAU_S, f64::INFINITY);
        Correction::Blended
    }

    /// The own rider's correction (spec 6.2.1 O4): like [`Self::correct`]
    /// with the own spring (150 ms), cap (max(0.3 m/s, 10 % of the speed),
    /// across too) and snap threshold ([`own_snap_threshold_m`]); an
    /// offset within the tolerance band decays over about a second.
    pub fn correct_own(
        &mut self,
        t: f64,
        delta: [f64; 3],
        rate: [f64; 3],
        speed: f64,
    ) -> Correction {
        // The correction itself decides (an offset still decaying – a path
        // swap's swerve, P3 – is not a reason to snap).
        let along = self.along.offset(t) + delta[0];
        let wide = self.wide(t);
        let far = if wide {
            along.abs() > WIDE_MAX_BLEND_M
        } else {
            delta[0].abs() > own_snap_threshold_m(speed)
        };
        if far {
            self.clear();
            return Correction::Snapped;
        }
        let lateral = self.lateral.offset(t) + delta[1];
        let tau = if along.abs() < OWN_BAND_ALONG_M && lateral.abs() < OWN_BAND_LATERAL_M {
            OWN_BAND_TAU_S
        } else {
            OWN_TAU_S
        };
        let cap = own_cap(speed);
        let along_cap = if wide {
            wide_cap(speed, along, OWN_WIDE_CAP_SHARE)
        } else {
            cap
        };
        self.along
            .add_with_rate(t, delta[0], rate[0], tau, along_cap);
        self.lateral.add_with_rate(t, delta[1], rate[1], tau, cap);
        self.heading
            .add_with_rate(t, delta[2], rate[2], tau, f64::INFINITY);
        Correction::Blended
    }

    /// (along, lateral, heading) at `t`.
    pub fn at(&self, t: f64) -> (f64, f64, f64) {
        (
            self.along.offset(t),
            self.lateral.offset(t),
            self.heading.offset(t),
        )
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn active(&self, t: f64) -> bool {
        self.along.active(t) || self.lateral.active(t) || self.heading.active(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worst_rate(b: &OffsetBlend, from: f64, to: f64) -> f64 {
        let mut worst: f64 = 0.0;
        let mut t = from;
        while t < to {
            worst = worst.max(b.at(t).1.abs());
            t += 0.001;
        }
        worst
    }

    /// A small error decays with the 100 ms spring: 95 % gone in ~0.5 s,
    /// no overshoot, the drawn velocity continuous (the offset's rate
    /// starts at 0).
    #[test]
    fn a_small_error_decays_like_a_critically_damped_spring() {
        let mut b = OffsetBlend::default();
        b.add(1.0, 0.3, ALONG_TAU_S, along_cap(11.1));
        assert_eq!(b.at(1.0), (0.3, 0.0));
        assert!(b.offset(1.5).abs() < 0.3 * 0.05);
        let mut last = 0.3;
        for i in 1..1000 {
            let e = b.offset(1.0 + f64::from(i) * 0.002);
            assert!(e >= 0.0 && e <= last + 1e-12, "overshoot or growth at {i}");
            last = e;
        }
    }

    /// The correction speed never exceeds the cap: at 40 km/h 2.8 m/s; a
    /// 2.5 m error (below the snap threshold) needs ~1 s.
    #[test]
    fn the_correction_speed_is_capped() {
        let v = 40.0 / 3.6;
        let cap = along_cap(v);
        assert!((cap - 2.777).abs() < 0.01);
        for e in [0.1, 0.5, 1.0, 2.5] {
            let mut b = OffsetBlend::default();
            b.add(0.0, e, ALONG_TAU_S, cap);
            assert!(worst_rate(&b, 0.0, 3.0) <= cap + 1e-6, "{e}");
        }
        let mut b = OffsetBlend::default();
        b.add(0.0, 1.0, ALONG_TAU_S, cap);
        // 1 m within 0.3 m after 0.5 s (within 1 m at once, 6.2.1).
        assert!(b.offset(0.5) < 0.3, "{}", b.offset(0.5));
        // Slow riders: 1 m/s.
        let mut b = OffsetBlend::default();
        b.add(0.0, 1.0, ALONG_TAU_S, along_cap(1.0));
        assert!(worst_rate(&b, 0.0, 3.0) <= 1.0 + 1e-6);
    }

    /// A second correction while the first decays starts from where the
    /// first is, with its rate: the drawn place and velocity never step.
    #[test]
    fn a_new_correction_continues_from_the_old_one() {
        let mut b = OffsetBlend::default();
        b.add(0.0, 0.5, ALONG_TAU_S, 2.8);
        let (e, v) = b.at(0.08);
        b.add(0.08, 0.2, ALONG_TAU_S, 2.8);
        let (e2, v2) = b.at(0.08);
        assert!((e2 - (e + 0.2)).abs() < 1e-12);
        assert!((v2 - v).abs() < 1e-12);
        // An exact cancel leaves nothing.
        let mut b = OffsetBlend::default();
        b.add(0.0, 0.5, ALONG_TAU_S, 2.8);
        b.add(0.0, -0.5, ALONG_TAU_S, 2.8);
        assert!(!b.active(0.0));
    }

    /// The truth's speed changed with the data (the guess rode 0.3 m/s
    /// too fast): the offset takes the difference as its rate, so the
    /// drawn velocity does not step, and decays to 0.
    #[test]
    fn a_speed_change_keeps_the_drawn_velocity() {
        let mut b = OffsetBlend::default();
        b.add_with_rate(0.0, 0.0, 0.3, ALONG_TAU_S, 2.8);
        assert_eq!(b.at(0.0), (0.0, 0.3));
        assert!(b.active(0.0));
        assert!(b.offset(0.1) > 0.0 && b.offset(1.0).abs() < 0.01);
        // The rate is capped too.
        b.add_with_rate(1.0, 0.0, 9.0, ALONG_TAU_S, 2.8);
        assert!((b.at(1.0).1 - 2.8).abs() < 0.01);
    }

    /// R5: above the threshold the rider is drawn at the new place at
    /// once; below it blends. 40 km/h: ~3 m; slow: 1.5 m; never above 10.
    #[test]
    fn large_errors_snap() {
        let v = 40.0 / 3.6;
        assert!((snap_threshold_m(v) - 3.05).abs() < 0.05);
        assert_eq!(snap_threshold_m(0.5), MIN_SNAP_M);
        assert_eq!(snap_threshold_m(100.0), MAX_BLEND_M);
        let mut o = VisualOffset::default();
        assert_eq!(
            o.correct(0.0, [2.0, 0.1, 0.0], [0.0; 3], v),
            Correction::Blended
        );
        assert!(o.active(0.0));
        assert_eq!(
            o.correct(0.01, [2.0, 0.0, 0.0], [0.0; 3], v),
            Correction::Snapped
        );
        assert!(!o.active(0.01));
        assert_eq!(
            o.correct(0.0, [2.0, 0.0, 0.0], [0.0; 3], 1.0),
            Correction::Snapped
        );
    }

    /// Across: 150 ms and at most 1 m/s.
    #[test]
    fn the_own_rider_blends_tighter_and_snaps_beyond_a_second_of_the_cap() {
        let mut o = VisualOffset::default();
        // 40 km/h: cap 1.11 m/s; 0.5 m blends, without a step in place.
        assert_eq!(
            o.correct_own(0.0, [0.5, 0.1, 0.0], [0.0; 3], 11.1),
            Correction::Blended
        );
        assert!((o.at(0.0).0 - 0.5).abs() < 1e-9);
        assert!(worst_rate(&o.along, 0.0, 2.0) <= own_cap(11.1) + 1e-6);
        assert!(o.at(1.5).0.abs() < 0.02, "{:?}", o.at(1.5));
        // 1.5 m at 40 km/h is beyond a second of the cap: a snap.
        let mut o = VisualOffset::default();
        assert_eq!(
            o.correct_own(0.0, [1.5, 0.0, 0.0], [0.0; 3], 11.1),
            Correction::Snapped
        );
        assert_eq!(o.at(0.0), (0.0, 0.0, 0.0));
        // The tolerance band: 2 cm decays over about a second, not 0.15 s.
        let mut o = VisualOffset::default();
        o.correct_own(0.0, [0.02, 0.0, 0.0], [0.0; 3], 11.1);
        assert!(o.at(0.3).0 > 0.01, "{:?}", o.at(0.3));
        assert!(o.at(2.0).0 < 0.002);
    }

    #[test]
    fn the_lateral_offset_blends_at_most_one_metre_a_second() {
        let mut o = VisualOffset::default();
        o.correct(0.0, [0.0, 0.8, 0.05], [0.0; 3], 10.0);
        assert!(worst_rate(&o.lateral, 0.0, 3.0) <= 1.0 + 1e-6);
        assert!(o.at(0.0).1 == 0.8 && o.at(1.5).1.abs() < 0.04);
        assert!(o.at(1.0).2.abs() < 0.001);
    }

    /// 6.2.1 *The group rides on in a drop*: for 3 s after a drop, and until
    /// it is blended away, an error of metres is ridden off at a share of
    /// the speed instead of drawn at once; then the old limits hold again.
    #[test]
    fn after_a_drop_metres_are_blended() {
        let v = 11.1;
        for own in [false, true] {
            let mut o = VisualOffset::default();
            let correct = |o: &mut VisualOffset, t: f64, d: f64| {
                if own {
                    o.correct_own(t, [d, 0.0, 0.0], [0.0; 3], v)
                } else {
                    o.correct(t, [d, 0.0, 0.0], [0.0; 3], v)
                }
            };
            assert_eq!(correct(&mut o, 1.0, 12.0), Correction::Snapped);
            o.open_wide(10.0);
            assert_eq!(correct(&mut o, 10.0, 12.0), Correction::Blended);
            let share = if own {
                OWN_WIDE_CAP_SHARE
            } else {
                ALONG_CAP_SHARE
            };
            // Drawn ahead of its place: slower for a while, never backwards.
            let worst = worst_rate(&o.along, 10.0, 25.0);
            assert!(worst <= share * v * 1.01, "{worst}");
            assert!(o.wide(14.0), "still metres to go");
            assert!(!o.wide(30.0));
            assert_eq!(correct(&mut o, 30.0, 12.0), Correction::Snapped);
            o.open_wide(40.0);
            assert_eq!(correct(&mut o, 40.0, 41.0), Correction::Snapped);
        }
        // A standing rider drawn too far ahead hardly rolls back.
        assert_eq!(wide_cap(0.0, 2.0, 0.15), WIDE_BACK_MIN_MPS);
        assert_eq!(wide_cap(0.0, -2.0, 0.15), ALONG_CAP_MIN_MPS);
    }
}
