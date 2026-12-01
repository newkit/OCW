//! The ride measures of spec 11.4.2 *1.* (S1): how smoothly a rider is
//! drawn – speed, acceleration and jerk along the path, the sideways
//! movement on the riding line, the heading rate against the road's
//! curvature, the steps a frame makes beyond the rider's own movement,
//! the time drawn from extrapolation and the stops – measured on the
//! places the client would draw, at the times of a (fake or recorded)
//! frame clock, never on a GPU.
//!
//! A [`RideTrack`] keeps the frames of one rider and computes its
//! [`RideMeasures`] at the end (the pure tests of 11.4.2 (a) ride a few
//! minutes; the frame-time recorder of S5 is the allocation-free one).
//! Riders move in 1D (spec 5.2): the measures are taken on the distance
//! along the path and the lateral offset in `f64`, not on 3D positions,
//! whose `f32` road geometry would show as jerk.
//!
//! Derivatives are taken over [`DERIVATIVE_WINDOW_S`] (the snapshot
//! interval): the speed is the distance moved in the last 0.1 s, the
//! acceleration the change of that speed over 0.1 s, the jerk the change
//! of the acceleration over 0.1 s – what a rider perceives as a surge or
//! a stall, without the per-frame noise of a 144 Hz clock. The steps
//! (a jump in one frame) are taken frame by frame.
//!
//! The thresholds of 11.4.2 *Pass / fail rules (Ride)* are the named
//! constants below; [`RideLimits`] applies them.

/// The window of the derivatives (s): speed, acceleration and jerk are
/// differences over this much time.
pub const DERIVATIVE_WINDOW_S: f64 = 0.1;

/// Own-rider correction above which a snapshot counts as a large one (m).
pub const LARGE_CORRECTION_M: f64 = 0.25;
/// A correction above this is a snap: the rider visibly jumps (m; the
/// prediction's `SNAP_THRESHOLD_M`, spec 5.2).
pub const SNAP_M: f64 = ocw_sim::prediction::SNAP_THRESHOLD_M;
/// Drawn acceleration vs the server's physics at p99 (m/s²).
pub const ACCEL_VS_PHYSICS_P99: f64 = 0.3;
/// No drawn acceleration above this, except at a marked jump (m/s²).
pub const MAX_ACCEL: f64 = 3.0;
/// Longitudinal jerk at p99 (m/s³).
pub const JERK_P99: f64 = 5.0;
/// Others drawn from extrapolation at most this long in a row (s; the
/// home Wi-Fi profile).
pub const MAX_EXTRAPOLATION_S: f64 = 0.25;
/// The catch-up after a gap moves a rider at most this far in one frame
/// (m) – also the largest step of a remote rider on the reference
/// profile (6.2.1 *Pass / fail*).
pub const MAX_CATCH_UP_STEP_M: f64 = 0.3;
/// On a LAN or home Wi-Fi no remote rider moves more than this in a
/// frame beyond its own movement (m; 6.2.1).
pub const MAX_STEP_LAN_M: f64 = 0.1;
/// Sideways acceleration holding a line on a straight or gently curved
/// road (m/s²) …
pub const LATERAL_ACCEL: f64 = 0.5;
/// … its change (m/s³) …
pub const LATERAL_JERK: f64 = 2.0;
/// … no sideways step beyond the rider's own sideways movement larger
/// than this in one frame (m) …
pub const LATERAL_STEP_M: f64 = 0.05;
/// … and a deliberate line change or junction blend at most this
/// sideways acceleration (m/s²).
pub const LINE_CHANGE_ACCEL: f64 = 1.5;
/// The heading may turn this much faster than the path's v · κ (rad/s).
pub const HEADING_RATE_MARGIN: f64 = 0.1;
/// Heading acceleration (rad/s²), except U-turn loops.
pub const HEADING_ACCEL: f64 = 1.0;
/// The same ride at 25, 30, 60 fps and a jittery clock gives the same
/// measures within this share.
pub const FRAME_RATE_SPREAD: f64 = 0.2;
/// A rider drawn slower than this while the server has it riding faster
/// than [`STOP_TRUE_SPEED`] stands (m/s).
pub const STOP_SPEED: f64 = 0.1;
/// See [`STOP_SPEED`] (m/s).
pub const STOP_TRUE_SPEED: f64 = 1.0;

/// One drawn frame of one rider.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RideSample {
    /// The frame's time (s).
    pub at_s: f64,
    /// Distance along the rider's path (m).
    pub distance: f64,
    /// Sideways offset from the centreline (m, positive = right).
    pub lateral: f64,
    /// The drawn direction of travel in the world (rad): the road's
    /// bearing plus the rider's heading relative to it.
    pub heading: f64,
    /// The path's curvature at the rider (1/m): the heading may turn at
    /// v · κ.
    pub curvature: f64,
    /// The server's own speed for this rider at this time (m/s), when the
    /// test knows it: the drawn acceleration is compared with it.
    pub truth_speed: Option<f64>,
    /// Drawn from extrapolation (no snapshot newer than the render time).
    pub extrapolated: bool,
    /// A designed jump in this frame (restart, teleport, world switch,
    /// rejoin): its step and the derivatives across it are not counted.
    pub jump: bool,
}

/// The frames of one rider (see the module docs).
#[derive(Debug, Clone, Default)]
pub struct RideTrack {
    frames: Vec<RideSample>,
    /// Own-rider corrections: (time, metres the snapshot moved the
    /// prediction).
    corrections: Vec<(f64, f64)>,
}

/// What a [`RideTrack`] measured (after the warm-up).
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize)]
pub struct RideMeasures {
    /// Frames and seconds counted.
    pub frames: usize,
    pub seconds: f64,
    /// The largest step of the drawn place in one frame beyond the
    /// rider's own movement (m), and the frame's time.
    pub step_max_m: f64,
    pub step_max_at_s: f64,
    /// Steps above [`MAX_STEP_LAN_M`] and above [`MAX_CATCH_UP_STEP_M`].
    pub steps_over_lan: usize,
    pub steps_over_catch_up: usize,
    /// Drawn speed (m/s): mean.
    pub speed_mean: f64,
    /// Drawn longitudinal acceleration |a| (m/s²): p99 and max.
    pub accel_p99: f64,
    pub accel_max: f64,
    /// |drawn − server's| acceleration (m/s²) at p99 (0 without truth).
    pub accel_vs_truth_p99: f64,
    /// Longitudinal jerk |j| (m/s³): p99 and max.
    pub jerk_p99: f64,
    pub jerk_max: f64,
    /// Time drawn standing while the server's rider rides (s): total and
    /// the longest stop.
    pub stopped_s: f64,
    pub longest_stop_s: f64,
    /// The longest run drawn from extrapolation (s), and the largest step
    /// in the frame it ended (m).
    pub longest_extrapolation_s: f64,
    pub catch_up_max_m: f64,
    /// Sideways acceleration |a| (m/s²): p99 and max; lateral jerk
    /// (m/s³): p99 and max; the largest sideways step beyond the own
    /// sideways movement (m).
    pub lateral_accel_p99: f64,
    pub lateral_accel_max: f64,
    pub lateral_jerk_p99: f64,
    pub lateral_jerk_max: f64,
    pub lateral_step_max_m: f64,
    /// How much faster the heading turned than v · κ of the path (rad/s,
    /// max, 0 if never), and the heading acceleration (rad/s²): p99, max.
    pub heading_excess_max: f64,
    pub heading_accel_p99: f64,
    pub heading_accel_max: f64,
    /// Own-rider corrections: above [`crate::motion::CORRECTION_M`],
    /// above [`LARGE_CORRECTION_M`], snaps above [`SNAP_M`]; per minute
    /// for the first two.
    pub corrections: usize,
    pub large_corrections: usize,
    pub snaps: usize,
    pub corrections_per_min: f64,
    pub large_corrections_per_min: f64,
    pub correction_max_m: f64,
}

/// The `q` quantile (0 … 1) of `v` by nearest rank (0 when empty).
pub fn quantile(v: &[f64], q: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s: Vec<f64> = v.to_vec();
    s.sort_by(f64::total_cmp);
    let rank = ((q.clamp(0.0, 1.0) * s.len() as f64).ceil() as usize).clamp(1, s.len());
    s[rank - 1]
}

fn max_of(v: &[f64]) -> f64 {
    v.iter().copied().fold(0.0, f64::max)
}

/// The smallest angle from `a` to `b` (rad, −π … π).
pub fn angle_diff(a: f64, b: f64) -> f64 {
    let d = (b - a).rem_euclid(std::f64::consts::TAU);
    if d > std::f64::consts::PI {
        d - std::f64::consts::TAU
    } else {
        d
    }
}

impl RideTrack {
    /// One drawn frame. Frames must come in time order; a frame at the
    /// same time as the last one is ignored.
    pub fn push(&mut self, s: RideSample) {
        if self.frames.last().is_some_and(|l| s.at_s <= l.at_s) {
            return;
        }
        self.frames.push(s);
    }

    /// A snapshot moved the own prediction by `metres` at `at_s`.
    pub fn correction(&mut self, at_s: f64, metres: f64) {
        self.corrections.push((at_s, metres.abs()));
    }

    pub fn frames(&self) -> &[RideSample] {
        &self.frames
    }

    /// The index of the last frame at or before `t` (frames are sorted).
    fn at_or_before(&self, t: f64) -> Option<usize> {
        let i = self.frames.partition_point(|f| f.at_s <= t);
        i.checked_sub(1)
    }

    /// The measures of the frames after `warmup_s` from the first.
    pub fn measures(&self, warmup_s: f64) -> RideMeasures {
        let f = &self.frames;
        let mut m = RideMeasures::default();
        let Some(first) = f.first() else {
            return m;
        };
        let start = first.at_s + warmup_s;
        let w = DERIVATIVE_WINDOW_S;
        // A designed jump: the derivatives whose window spans one are not
        // counted (the frame of the jump and those within 3 windows).
        let jumps: Vec<f64> = f.iter().filter(|s| s.jump).map(|s| s.at_s).collect();
        let near_jump = |t: f64| jumps.iter().any(|j| t >= *j && t - j < 3.0 * w + 1e-9);
        // Windowed values at frame i: the speed over [t − w, t].
        let back = |i: usize| -> Option<usize> {
            let j = self.at_or_before(f[i].at_s - w + 1e-9)?;
            (j < i).then_some(j)
        };
        let n = f.len();
        let mut speed = vec![None; n];
        let mut lat_v = vec![None; n];
        let mut head_rate = vec![None; n];
        let mut true_speed = vec![None; n];
        for i in 0..n {
            if let Some(j) = back(i) {
                let dt = f[i].at_s - f[j].at_s;
                speed[i] = Some((f[i].distance - f[j].distance) / dt);
                lat_v[i] = Some((f[i].lateral - f[j].lateral) / dt);
                head_rate[i] = Some(angle_diff(f[j].heading, f[i].heading) / dt);
                if let (Some(a), Some(b)) = (f[j].truth_speed, f[i].truth_speed) {
                    true_speed[i] = Some((a + b) / 2.0);
                }
            }
        }
        let diff = |series: &[Option<f64>]| -> Vec<Option<f64>> {
            (0..n)
                .map(|i| {
                    let j = back(i)?;
                    let (a, b) = (series[j]?, series[i]?);
                    Some((b - a) / (f[i].at_s - f[j].at_s))
                })
                .collect()
        };
        let accel = diff(&speed);
        let jerk = diff(&accel);
        let lat_a = diff(&lat_v);
        let lat_j = diff(&lat_a);
        let head_a = diff(&head_rate);
        let true_a = diff(&true_speed);
        let (mut acc, mut jer, mut vs, mut la, mut lj, mut ha) =
            (vec![], vec![], vec![], vec![], vec![], vec![]);
        let mut speeds = vec![];
        let (mut stop_run, mut extra_run) = (0.0f64, 0.0f64);
        let mut was_extrapolated = false;
        for i in 0..n {
            let s = f[i];
            if s.at_s < start {
                continue;
            }
            m.frames += 1;
            let dt = if i > 0 { s.at_s - f[i - 1].at_s } else { 0.0 };
            m.seconds += dt;
            let counted = !near_jump(s.at_s);
            // Steps beyond the own movement: the place predicted from the
            // velocity of one of the two frames before (the smaller miss,
            // so a jump counts in its own frame only, not again in the
            // next one whose last velocity contains it).
            if i >= 3 && !s.jump && !f[i - 1].jump {
                let b = f[i - 1];
                let miss = |k: usize| {
                    let (p, q) = (f[i - 1 - k], f[i - k]);
                    let span = q.at_s - p.at_s;
                    let v = (q.distance - p.distance) / span;
                    let vl = (q.lateral - p.lateral) / span;
                    let step = (s.distance - (b.distance + v * dt)).abs();
                    let lstep = (s.lateral - (b.lateral + vl * dt)).abs();
                    (step.hypot(lstep), lstep)
                };
                let (m1, m2) = (miss(1), miss(2));
                let (both, lstep) = if m1.0 <= m2.0 || f[i - 2].jump {
                    m1
                } else {
                    m2
                };
                if both > m.step_max_m {
                    m.step_max_m = both;
                    m.step_max_at_s = s.at_s;
                }
                m.steps_over_lan += usize::from(both > MAX_STEP_LAN_M);
                m.steps_over_catch_up += usize::from(both > MAX_CATCH_UP_STEP_M);
                m.lateral_step_max_m = m.lateral_step_max_m.max(lstep);
                if was_extrapolated && !s.extrapolated {
                    m.catch_up_max_m = m.catch_up_max_m.max(both);
                }
            }
            // Extrapolation runs.
            if s.extrapolated {
                extra_run += dt;
                m.longest_extrapolation_s = m.longest_extrapolation_s.max(extra_run);
            } else {
                extra_run = 0.0;
            }
            was_extrapolated = s.extrapolated;
            if let Some(v) = speed[i] {
                speeds.push(v);
                // Stops: drawn standing while the server's rider rides.
                if v < STOP_SPEED && s.truth_speed.is_some_and(|t| t > STOP_TRUE_SPEED) {
                    stop_run += dt;
                    m.stopped_s += dt;
                    m.longest_stop_s = m.longest_stop_s.max(stop_run);
                } else {
                    stop_run = 0.0;
                }
                // The heading against v · κ.
                if let Some(r) = head_rate[i]
                    && counted
                {
                    let allowed = (v * s.curvature).abs();
                    m.heading_excess_max = m.heading_excess_max.max(r.abs() - allowed);
                }
            }
            if !counted {
                continue;
            }
            if let Some(a) = accel[i] {
                acc.push(a.abs());
                if let Some(t) = true_a[i] {
                    vs.push((a - t).abs());
                }
            }
            if let Some(j) = jerk[i] {
                jer.push(j.abs());
            }
            if let Some(a) = lat_a[i] {
                la.push(a.abs());
            }
            if let Some(j) = lat_j[i] {
                lj.push(j.abs());
            }
            if let Some(a) = head_a[i] {
                ha.push(a.abs());
            }
        }
        m.speed_mean = if speeds.is_empty() {
            0.0
        } else {
            speeds.iter().sum::<f64>() / speeds.len() as f64
        };
        m.accel_p99 = quantile(&acc, 0.99);
        m.accel_max = max_of(&acc);
        m.accel_vs_truth_p99 = quantile(&vs, 0.99);
        m.jerk_p99 = quantile(&jer, 0.99);
        m.jerk_max = max_of(&jer);
        m.lateral_accel_p99 = quantile(&la, 0.99);
        m.lateral_accel_max = max_of(&la);
        m.lateral_jerk_p99 = quantile(&lj, 0.99);
        m.lateral_jerk_max = max_of(&lj);
        m.heading_accel_p99 = quantile(&ha, 0.99);
        m.heading_accel_max = max_of(&ha);
        for &(t, c) in &self.corrections {
            if t < start {
                continue;
            }
            m.corrections += usize::from(c > crate::motion::CORRECTION_M);
            m.large_corrections += usize::from(c > LARGE_CORRECTION_M);
            m.snaps += usize::from(c > SNAP_M);
            m.correction_max_m = m.correction_max_m.max(c);
        }
        let minutes = m.seconds / 60.0;
        if minutes > 0.0 {
            m.corrections_per_min = m.corrections as f64 / minutes;
            m.large_corrections_per_min = m.large_corrections as f64 / minutes;
        }
        m
    }
}

/// Which rows of 11.4.2's ride table a check applies (they differ by the
/// network profile and by what the rider does).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RideLimits {
    /// Largest step in a frame beyond the own movement (m).
    pub step_m: f64,
    /// Large own corrections (> [`LARGE_CORRECTION_M`]) a minute.
    pub large_corrections_per_min: f64,
    /// Whether a snap is allowed (only after an outage longer than 1 s).
    pub snap_allowed: bool,
    pub accel_vs_truth_p99: f64,
    pub accel_max: f64,
    pub jerk_p99: f64,
    pub extrapolation_s: f64,
    pub catch_up_m: f64,
    /// Sideways acceleration (m/s²): [`LATERAL_ACCEL`] holding a line,
    /// [`LINE_CHANGE_ACCEL`] through a line change or junction blend.
    pub lateral_accel: f64,
    pub lateral_jerk: f64,
    pub lateral_step_m: f64,
    pub heading_margin: f64,
    pub heading_accel: f64,
}

impl RideLimits {
    /// Local server or a LAN.
    pub const LAN: Self = Self {
        step_m: MAX_STEP_LAN_M,
        large_corrections_per_min: 0.0,
        snap_allowed: false,
        accel_vs_truth_p99: ACCEL_VS_PHYSICS_P99,
        accel_max: MAX_ACCEL,
        jerk_p99: JERK_P99,
        extrapolation_s: MAX_EXTRAPOLATION_S,
        catch_up_m: MAX_CATCH_UP_STEP_M,
        lateral_accel: LATERAL_ACCEL,
        lateral_jerk: LATERAL_JERK,
        lateral_step_m: LATERAL_STEP_M,
        heading_margin: HEADING_RATE_MARGIN,
        heading_accel: HEADING_ACCEL,
    };
    /// Home Wi-Fi: a large correction at most once a minute.
    pub const WIFI: Self = Self {
        large_corrections_per_min: 1.0,
        ..Self::LAN
    };
    /// Mobile 4G, transatlantic, the 6.2.1 reference: steps up to the
    /// catch-up limit, three large corrections a minute.
    pub const MOBILE: Self = Self {
        step_m: MAX_CATCH_UP_STEP_M,
        large_corrections_per_min: 3.0,
        ..Self::LAN
    };

    /// Through a line change or a junction blend.
    pub fn line_change(self) -> Self {
        Self {
            lateral_accel: LINE_CHANGE_ACCEL,
            ..self
        }
    }

    /// The rules `m` breaks, in words (empty: it passes).
    pub fn check(&self, m: &RideMeasures) -> Vec<String> {
        let mut out = Vec::new();
        let mut over = |name: &str, value: f64, limit: f64| {
            if value > limit + 1e-12 {
                out.push(format!("{name} {value:.3} > {limit}"));
            }
        };
        over("step (m)", m.step_max_m, self.step_m);
        over(
            "large corrections a minute",
            m.large_corrections_per_min,
            self.large_corrections_per_min,
        );
        if !self.snap_allowed {
            over("snaps", m.snaps as f64, 0.0);
        }
        over(
            "accel vs physics p99 (m/s²)",
            m.accel_vs_truth_p99,
            self.accel_vs_truth_p99,
        );
        over("accel max (m/s²)", m.accel_max, self.accel_max);
        over("jerk p99 (m/s³)", m.jerk_p99, self.jerk_p99);
        over(
            "extrapolated in a row (s)",
            m.longest_extrapolation_s,
            self.extrapolation_s,
        );
        over("catch-up step (m)", m.catch_up_max_m, self.catch_up_m);
        over(
            "lateral accel max (m/s²)",
            m.lateral_accel_max,
            self.lateral_accel,
        );
        over(
            "lateral jerk p99 (m/s³)",
            m.lateral_jerk_p99,
            self.lateral_jerk,
        );
        over(
            "lateral step (m)",
            m.lateral_step_max_m,
            self.lateral_step_m,
        );
        over(
            "heading rate over v·κ (rad/s)",
            m.heading_excess_max,
            self.heading_margin,
        );
        over(
            "heading accel p99 (rad/s²)",
            m.heading_accel_p99,
            self.heading_accel,
        );
        out
    }
}

/// The relative difference of two values, against the larger one, with
/// `floor` as the smallest denominator (two tiny values are equal).
pub fn relative_diff(a: f64, b: f64, floor: f64) -> f64 {
    (a - b).abs() / a.abs().max(b.abs()).max(floor)
}

/// Frame-rate independence (11.4.2): the measures of the same ride at
/// another frame clock differ from `base` by at most
/// [`FRAME_RATE_SPREAD`]; the names of those that differ more. `floors`
/// keep values near zero from counting: (acceleration m/s², jerk m/s³,
/// step m).
pub fn frame_rate_differences(
    base: &RideMeasures,
    other: &RideMeasures,
    floors: (f64, f64, f64),
) -> Vec<String> {
    let (fa, fj, fs) = floors;
    let rows = [
        ("speed_mean", base.speed_mean, other.speed_mean, 1.0),
        ("accel_p99", base.accel_p99, other.accel_p99, fa),
        ("jerk_p99", base.jerk_p99, other.jerk_p99, fj),
        ("step_max_m", base.step_max_m, other.step_max_m, fs),
        (
            "lateral_accel_p99",
            base.lateral_accel_p99,
            other.lateral_accel_p99,
            fa,
        ),
    ];
    rows.iter()
        .filter(|(_, a, b, floor)| relative_diff(*a, *b, *floor) > FRAME_RATE_SPREAD)
        .map(|(n, a, b, _)| format!("{n}: {a:.4} vs {b:.4}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ride of `secs` at `hz` frames a second, `f(t) -> sample`.
    fn ride(hz: f64, secs: f64, f: impl Fn(f64) -> RideSample) -> RideTrack {
        let mut track = RideTrack::default();
        let n = (secs * hz) as usize;
        for i in 0..=n {
            let t = i as f64 / hz;
            track.push(RideSample { at_s: t, ..f(t) });
        }
        track
    }

    fn steady(v: f64) -> impl Fn(f64) -> RideSample {
        move |t| RideSample {
            distance: 100.0 + v * t,
            lateral: 1.5,
            truth_speed: Some(v),
            ..Default::default()
        }
    }

    #[test]
    fn a_constant_speed_has_no_acceleration_jerk_or_step() {
        for hz in [25.0, 30.0, 60.0, 144.0] {
            let m = ride(hz, 30.0, steady(11.0)).measures(5.0);
            assert!((m.speed_mean - 11.0).abs() < 1e-9, "{hz}: {m:?}");
            assert!(m.accel_max < 1e-6 && m.jerk_max < 1e-6, "{hz}: {m:?}");
            assert!(m.step_max_m < 1e-9 && m.lateral_step_max_m < 1e-9);
            assert!(m.accel_vs_truth_p99 < 1e-6);
            assert!(
                RideLimits::LAN.check(&m).is_empty(),
                "{:?}",
                RideLimits::LAN.check(&m)
            );
            assert!((m.seconds - 25.0).abs() < 2.0 / hz);
        }
    }

    #[test]
    fn a_gentle_acceleration_matches_the_physics() {
        // 0.5 m/s² from 5 m/s, the server's speed the same.
        let m = ride(60.0, 20.0, |t| RideSample {
            distance: 5.0 * t + 0.25 * t * t,
            truth_speed: Some(5.0 + 0.5 * t),
            ..Default::default()
        })
        .measures(5.0);
        assert!((m.accel_p99 - 0.5).abs() < 1e-6, "{m:?}");
        assert!(m.jerk_p99 < 1e-6, "{m:?}");
        assert!(m.accel_vs_truth_p99 < 1e-6, "{m:?}");
        assert!(RideLimits::LAN.check(&m).is_empty());
    }

    #[test]
    fn a_step_of_30_cm_is_found_in_its_frame() {
        let m = ride(60.0, 20.0, |t| RideSample {
            distance: 10.0 * t + if t >= 10.0 { 0.3 } else { 0.0 },
            truth_speed: Some(10.0),
            ..Default::default()
        })
        .measures(5.0);
        assert!((m.step_max_m - 0.3).abs() < 1e-6, "{m:?}");
        assert!((m.step_max_at_s - 10.0).abs() < 1.0 / 60.0, "{m:?}");
        assert_eq!(m.steps_over_lan, 1);
        assert_eq!(m.steps_over_catch_up, 0, "0.3 m is not over 0.3 m");
        // The surge shows as acceleration and jerk.
        assert!(m.accel_max > MAX_ACCEL, "{m:?}");
        assert!(m.jerk_max > JERK_P99, "{m:?}");
        let broken = RideLimits::LAN.check(&m);
        assert!(broken.iter().any(|b| b.starts_with("step")), "{broken:?}");
        assert!(
            RideLimits::MOBILE
                .check(&m)
                .iter()
                .all(|b| !b.starts_with("step"))
        );
    }

    #[test]
    fn a_marked_jump_is_not_a_step() {
        let m = ride(60.0, 20.0, |t| RideSample {
            distance: 10.0 * t + if t >= 10.0 { 500.0 } else { 0.0 },
            jump: (t - 10.0).abs() < 1e-9,
            ..Default::default()
        })
        .measures(5.0);
        assert!(m.step_max_m < 1e-6, "{m:?}");
        assert!(m.accel_max < 1e-6, "{m:?}");
    }

    #[test]
    fn a_hairpin_within_v_kappa_passes_and_a_swerve_does_not() {
        // A 12 m radius hairpin at 6 m/s, entered and left over 10 m
        // transition curves (the curvature ramps, as the rounded corners
        // of `ocw_world::path` do): the heading turns at v · κ.
        let (v, r, l) = (6.0, 12.0, 10.0);
        let hold = std::f64::consts::PI * r - l;
        // Heading and curvature at `s` metres into the curve.
        let curve = move |s: f64| -> (f64, f64) {
            let k = 1.0 / r;
            if s <= 0.0 {
                (0.0, 0.0)
            } else if s < l {
                (s * s / (2.0 * l * r), k * s / l)
            } else if s < l + hold {
                (l / (2.0 * r) + (s - l) / r, k)
            } else if s < 2.0 * l + hold {
                let u = 2.0 * l + hold - s;
                (std::f64::consts::PI - u * u / (2.0 * l * r), k * u / l)
            } else {
                (std::f64::consts::PI, 0.0)
            }
        };
        let hairpin = move |t: f64| {
            let d = v * t;
            let (heading, curvature) = curve(d - 60.0);
            RideSample {
                distance: d,
                heading,
                curvature,
                truth_speed: Some(v),
                ..Default::default()
            }
        };
        let m = ride(60.0, 30.0, hairpin).measures(5.0);
        assert!(
            m.heading_excess_max <= HEADING_RATE_MARGIN,
            "the turn rate is v · κ: {m:?}"
        );
        // Through the transition the rate grows by v² / (l · r) = 0.3 rad/s².
        assert!(m.heading_accel_p99 <= HEADING_ACCEL, "{m:?}");
        // The same path drawn with a 0.2 rad wobble in one frame.
        let m = ride(60.0, 30.0, |t| {
            let mut s = hairpin(t);
            if (t - 6.0).abs() < 0.5 / 60.0 {
                s.heading += 0.2;
            }
            s
        })
        .measures(5.0);
        assert!(m.heading_excess_max > HEADING_RATE_MARGIN, "{m:?}");
    }

    #[test]
    fn a_line_change_is_measured_sideways() {
        // A 1.2 m line change over 2 s as a smooth step (cosine): peak
        // sideways acceleration 1.2 · π² / (2 · 2²) ≈ 1.48 m/s².
        let m = ride(60.0, 20.0, |t| {
            let u = ((t - 10.0) / 2.0).clamp(0.0, 1.0);
            RideSample {
                distance: 10.0 * t,
                lateral: 1.5 + 1.2 * (1.0 - (std::f64::consts::PI * u).cos()) / 2.0,
                ..Default::default()
            }
        })
        .measures(5.0);
        assert!(
            m.lateral_accel_max > LATERAL_ACCEL && m.lateral_accel_max < LINE_CHANGE_ACCEL,
            "{m:?}"
        );
        assert!(m.lateral_step_max_m < LATERAL_STEP_M);
        assert!(!RideLimits::LAN.check(&m).is_empty());
        let as_change = RideLimits::LAN.line_change().check(&m);
        assert!(
            as_change.iter().all(|b| !b.starts_with("lateral accel")),
            "{as_change:?}"
        );
    }

    #[test]
    fn stops_extrapolation_and_catch_up_are_found() {
        // The rider stands for 0.4 s (no snapshot), then jumps 4 m ahead.
        let m = ride(60.0, 20.0, |t| {
            let held = (10.0..10.4).contains(&t);
            RideSample {
                distance: if held { 100.0 } else { 10.0 * t },
                truth_speed: Some(10.0),
                extrapolated: held,
                ..Default::default()
            }
        })
        .measures(5.0);
        assert!((m.longest_stop_s - 0.3).abs() < 0.05, "{m:?}");
        assert!((m.longest_extrapolation_s - 0.4).abs() < 0.03, "{m:?}");
        assert!(m.catch_up_max_m > 3.5, "{m:?}");
        let broken = RideLimits::WIFI.check(&m);
        assert!(
            broken.iter().any(|b| b.starts_with("extrapolated")),
            "{broken:?}"
        );
        assert!(
            broken.iter().any(|b| b.starts_with("catch-up")),
            "{broken:?}"
        );
    }

    #[test]
    fn corrections_are_counted_per_minute() {
        let mut t = ride(60.0, 65.0, steady(10.0));
        for i in 0..600 {
            let at = f64::from(i) * 0.1;
            t.correction(
                at,
                if i == 300 {
                    0.4
                } else if i % 10 == 0 {
                    0.03
                } else {
                    0.001
                },
            );
        }
        t.correction(64.0, 6.0);
        let m = t.measures(5.0);
        // From 5 s: corrections at 6, 7, … 59 s (55 of > 2 cm, the 0.4 m one
        // among them at 30 s) and the snap.
        assert_eq!(m.large_corrections, 2);
        assert_eq!(m.snaps, 1);
        assert_eq!(m.corrections, 56);
        assert!((m.large_corrections_per_min - 2.0).abs() < 0.01, "{m:?}");
        assert!(
            RideLimits::WIFI
                .check(&m)
                .iter()
                .any(|b| b.starts_with("snaps"))
        );
        assert!(
            RideLimits::MOBILE
                .check(&m)
                .iter()
                .any(|b| b.starts_with("snaps"))
        );
    }

    #[test]
    fn the_same_ride_at_other_frame_rates_measures_the_same() {
        let accel = |t: f64| RideSample {
            distance: 5.0 * t + 0.1 * t * t + 0.05 * (t * 0.7).sin(),
            ..Default::default()
        };
        let base = ride(60.0, 40.0, accel).measures(5.0);
        for hz in [25.0, 30.0, 144.0] {
            let other = ride(hz, 40.0, accel).measures(5.0);
            let d = frame_rate_differences(&base, &other, (0.05, 0.5, 0.01));
            assert!(d.is_empty(), "{hz}: {d:?}");
        }
        // A real difference is reported.
        let jumpy = ride(60.0, 40.0, |t| {
            let mut s = accel(t);
            s.distance += 0.2 * ((t * 10.0).floor() % 2.0);
            s
        })
        .measures(5.0);
        assert!(!frame_rate_differences(&base, &jumpy, (0.05, 0.5, 0.01)).is_empty());
    }

    #[test]
    fn quantile_and_angle_helpers() {
        let v: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(quantile(&v, 0.99), 99.0);
        assert_eq!(quantile(&v, 0.5), 50.0);
        assert_eq!(quantile(&v, 1.0), 100.0);
        assert_eq!(quantile(&[], 0.5), 0.0);
        assert!((angle_diff(3.1, -3.1) - (std::f64::consts::TAU - 6.2)).abs() < 1e-12);
        assert!((angle_diff(0.2, 0.1) + 0.1).abs() < 1e-12);
    }
}
