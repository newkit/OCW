//! The playback clock for the other riders (spec 6.2.1 R1, R2): the server
//! tick at which they are drawn, a little in the past so there is
//! (nearly) always a newer snapshot to move towards.
//!
//! **R1 – timed by the server's tick.** Every snapshot carries its server
//! tick; its *lead* is its arrival time minus the tick's time. The lowest
//! lead of the last [`WINDOW_S`] is the fastest path through the network
//! (and the server's pacing); the server's tick now is estimated from it,
//! and every other snapshot is *late* by its lead above that. Jitter, a
//! frame's late read and the server's own pacing all show as lateness, and
//! none of them moves anyone.
//!
//! **R2 – an adaptive delay (jitter buffer).** The others are drawn
//! `delay` behind that estimate, with `delay = snapshot interval + p95 of
//! the lateness over the last 10 s + 20 ms`, bounded to
//! [`MIN_DELAY_S`] – [`MAX_DELAY_S`] (at 10 Hz 120 – 300 ms; at 20 Hz from
//! 70 ms). The delay never steps: the playback runs up to
//! [`MAX_RATE`] (5 %) slower to grow it and at most [`SHRINK_RATE`] (2 %)
//! faster to shrink it, and shrinks only after [`SHRINK_AFTER_S`] without
//! a reason to grow (a rising target, a dry buffer). The playback's
//! position is continuous: between snapshots it runs on at the last rate,
//! so a reader can ask for any time without changing the clock (the
//! view is drawn from `&self`). A lead more than [`RESYNC_S`] away from
//! the estimate is a new clock (a new session, a world switch, a long
//! stall): the playback starts again there.

use std::collections::VecDeque;

use ocw_core::SIM_DT;

/// The window of arrivals the estimate and the lateness come from (s).
pub const WINDOW_S: f64 = 10.0;
/// What is added to the interval and the p95 lateness (s).
pub const MARGIN_S: f64 = 0.02;
/// The shortest delay (s): today's fixed 120 ms at 10 Hz.
pub const MIN_DELAY_S: f64 = ocw_core::INTERPOLATION_DELAY_S;
/// The shortest delay at 20 Hz and faster (s).
pub const MIN_DELAY_FAST_S: f64 = 0.07;
/// The longest delay (s; 6.2.1 Q2 (b)).
pub const MAX_DELAY_S: f64 = 0.30;
/// The playback runs at most this much slower than real time (to grow
/// the delay) …
pub const MAX_RATE: f64 = 0.05;
/// … and at most this much faster (to shrink it).
pub const SHRINK_RATE: f64 = 0.02;
/// The delay shrinks only after this long without a reason to grow (s).
pub const SHRINK_AFTER_S: f64 = 10.0;
/// A lead further than this from the estimate is a new clock (s).
pub const RESYNC_S: f64 = 1.0;
/// How fast the playback steers towards its target (1/s): 10 ms off
/// changes the rate by 2 %.
const GAIN: f64 = 2.0;
/// Closer than this to its target the playback runs at real time (s): the
/// read times of the frames and the p95's small moves change no rate.
const DEADBAND_S: f64 = 0.005;
/// The rate changes by at most this much per snapshot (2 % a second at
/// 10 Hz): a rider's drawn speed never steps (0.2 % of 40 km/h is
/// 2 cm/s).
const RATE_SLEW: f64 = 0.002;

/// The rate towards `off` (s; positive: run faster), within `-slow` …
/// `fast`, at most [`RATE_SLEW`] from `rate`.
fn steer(rate: f64, off: f64, slow: f64, fast: f64) -> f64 {
    let want = if off.abs() < DEADBAND_S {
        1.0
    } else {
        1.0 + ((off - DEADBAND_S * off.signum()) * GAIN).clamp(-slow, fast)
    };
    rate + (want - rate).clamp(-RATE_SLEW, RATE_SLEW)
}

/// Without a snapshot the clocks keep a rate for this long, then run at
/// real time (s): a rate of a few percent held through a drop of 25 s
/// would move them by a second.
const RATE_HOLD_S: f64 = 1.0;

/// How far a clock at `rate` runs in `dt` seconds without a snapshot.
fn ran(dt: f64, rate: f64) -> f64 {
    let held = dt.min(RATE_HOLD_S);
    held * rate + (dt - held)
}

/// The playback clock (see the module docs). All times in seconds: the
/// client's clock for arrivals and `now`, the server's (tick × 20 ms) for
/// the playback.
#[derive(Debug, Clone)]
pub struct PlaybackClock {
    interval_s: f64,
    /// (arrival, lead) of the snapshots of the last [`WINDOW_S`].
    window: VecDeque<(f64, f64)>,
    /// The playback's position `p0` (server s) at client time `t0`, and
    /// the rate it runs at since.
    p0: f64,
    t0: f64,
    rate: f64,
    /// The server's present, as smoothly: `n0` at `t0`, running at
    /// `now_rate` towards the estimate (the estimate itself steps when the
    /// fastest arrival changes).
    n0: f64,
    now_rate: f64,
    started: bool,
    target_s: f64,
    /// The last time the delay had a reason to grow (client s).
    grow_s: f64,
}

impl Default for PlaybackClock {
    fn default() -> Self {
        Self {
            interval_s: 0.1,
            window: VecDeque::new(),
            p0: 0.0,
            t0: 0.0,
            rate: 1.0,
            n0: 0.0,
            now_rate: 1.0,
            started: false,
            target_s: MIN_DELAY_S,
            grow_s: f64::NEG_INFINITY,
        }
    }
}

impl PlaybackClock {
    /// The server's snapshot rate (`Welcome.broadcast_rate_hz`; 10 when
    /// an older server does not say).
    pub fn set_rate_hz(&mut self, hz: f64) {
        if hz.is_finite() && hz > 0.0 {
            self.interval_s = 1.0 / hz;
            self.target_s = self.target_s.max(self.min_delay_s());
        }
    }

    pub fn interval_s(&self) -> f64 {
        self.interval_s
    }

    /// The shortest delay at this rate (s).
    pub fn min_delay_s(&self) -> f64 {
        (self.interval_s + MARGIN_S).clamp(MIN_DELAY_FAST_S, MIN_DELAY_S)
    }

    /// Starts again (a new session, a world switch).
    pub fn reset(&mut self) {
        *self = Self {
            interval_s: self.interval_s,
            ..Self::default()
        };
    }

    pub fn started(&self) -> bool {
        self.started
    }

    fn base(&self) -> Option<f64> {
        self.window.iter().map(|(_, l)| *l).min_by(f64::total_cmp)
    }

    /// The server's time now (s), estimated from the fastest arrival.
    pub fn server_now_s(&self, now_s: f64) -> Option<f64> {
        Some(now_s - self.base()?)
    }

    /// The server time the others are drawn at, at client time `now_s`.
    pub fn playback_s(&self, now_s: f64) -> f64 {
        self.p0 + ran(now_s - self.t0, self.rate)
    }

    /// The server's time now as the playback sees it (s): the estimate of
    /// [`Self::server_now_s`] followed without a step (up to [`MAX_RATE`]
    /// off real time) – what is drawn "in the present" (6.2.1 Q3).
    pub fn present_s(&self, now_s: f64) -> f64 {
        self.n0 + ran(now_s - self.t0, self.now_rate)
    }

    pub fn present_tick(&self, now_s: f64) -> f64 {
        self.present_s(now_s) / SIM_DT
    }

    /// The same in server ticks.
    pub fn playback_tick(&self, now_s: f64) -> f64 {
        self.playback_s(now_s) / SIM_DT
    }

    /// The delay the others are drawn with now (s): the present minus
    /// the playback, both continuous.
    pub fn delay_s(&self, now_s: f64) -> f64 {
        if !self.started {
            return self.target_s;
        }
        self.present_s(now_s) - self.playback_s(now_s)
    }

    /// The delay the clock steers towards (s).
    pub fn target_s(&self) -> f64 {
        self.target_s
    }

    /// The playback's rate (1 = real time).
    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// The client's clock dropped `dropped_s` (a long frame whose time the
    /// app's clock did not advance, spec 6.2.1 N12): from now on a client
    /// time means a server time `dropped_s` later. The arrivals kept are
    /// moved to the new clock and the playback and the present jump on by
    /// the dropped time with it (the frame was that long), so the delay
    /// stays what it was instead of growing by every long frame (it grew
    /// to 0.8 s in the browser's start over the relay, and shrinks at only
    /// 2 %).
    pub fn shift_clock(&mut self, dropped_s: f64) {
        if dropped_s.is_nan() || dropped_s <= 0.0 {
            return;
        }
        for (at, lead) in &mut self.window {
            *at -= dropped_s;
            *lead -= dropped_s;
        }
        self.p0 += dropped_s;
        self.n0 += dropped_s;
    }

    /// The buffer ran dry at `now_s` (no data ahead of the playback): no
    /// shrinking for [`SHRINK_AFTER_S`].
    pub fn dry(&mut self, now_s: f64) {
        self.grow_s = now_s;
    }

    /// The p95 of the lateness in the window (s).
    pub fn lateness_p95_s(&self) -> f64 {
        let Some(base) = self.base() else {
            return 0.0;
        };
        let mut late: Vec<f64> = self.window.iter().map(|(_, l)| l - base).collect();
        late.sort_by(f64::total_cmp);
        let i = ((late.len() as f64 * 0.95).ceil() as usize).clamp(1, late.len()) - 1;
        late[i]
    }

    /// The snapshot of `tick` arrived at `arrival_s`, read at `now_s`
    /// (≥ `arrival_s`; the same where arrivals are not stamped).
    pub fn on_snapshot(&mut self, tick: u64, arrival_s: f64, now_s: f64) {
        let p_now = self.playback_s(now_s);
        let n_now = self.present_s(now_s);
        let lead = arrival_s - tick as f64 * SIM_DT;
        if self.base().is_some_and(|b| (lead - b).abs() > RESYNC_S) {
            // A new clock: start again from this snapshot.
            self.window.clear();
            self.started = false;
        }
        while self
            .window
            .front()
            .is_some_and(|(at, _)| *at < arrival_s - WINDOW_S)
        {
            self.window.pop_front();
        }
        self.window.push_back((arrival_s, lead));
        let target = (self.interval_s + self.lateness_p95_s() + MARGIN_S)
            .clamp(self.min_delay_s(), MAX_DELAY_S);
        if target > self.target_s + 1e-9 {
            self.grow_s = now_s;
        }
        self.target_s = target;
        let server_now = self.server_now_s(now_s).unwrap_or(0.0);
        let want = server_now - target;
        if !self.started || (want - p_now).abs() > RESYNC_S || (server_now - n_now).abs() > RESYNC_S
        {
            self.started = true;
            self.grow_s = now_s;
            self.p0 = want;
            self.n0 = server_now;
            self.t0 = now_s;
            self.rate = 1.0;
            self.now_rate = 1.0;
            return;
        }
        self.n0 = n_now;
        self.now_rate = steer(self.now_rate, server_now - n_now, MAX_RATE, MAX_RATE);
        // Positive: the playback lags its target (too much delay).
        let off = want - p_now;
        // Beyond the bound (the present's estimate moved on by more than
        // the playback may follow, e.g. the browser's first seconds read
        // every snapshot late, then the fastest arrival came 0.5 s earlier
        // and the others were drawn 0.8 s in the past; 6.2.1 N12): back
        // at the full rate at once, not only after 10 quiet seconds.
        let faster = if n_now - p_now > MAX_DELAY_S + DEADBAND_S {
            MAX_RATE
        } else if now_s - self.grow_s >= SHRINK_AFTER_S {
            SHRINK_RATE
        } else {
            0.0
        };
        if off < -0.005 {
            self.grow_s = now_s;
        }
        self.p0 = p_now;
        self.t0 = now_s;
        self.rate = steer(self.rate, off, MAX_RATE, faster);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A seeded uniform jitter of ±`j` s (SplitMix64).
    struct Jitter(u64, f64);

    impl Jitter {
        fn new(seed: u64, j: f64) -> Self {
            Self(seed, j)
        }

        fn next(&mut self) -> f64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            ((z >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * self.1
        }
    }

    /// Snapshots every 5th tick through a link with `jitter` (seeded),
    /// read at once; returns (time, delay, rate) after each one.
    fn ride(jitter: &mut Jitter, seconds: f64, clock: &mut PlaybackClock) -> Vec<(f64, f64, f64)> {
        let mut out = Vec::new();
        let mut arrivals: Vec<(f64, u64)> = (1..=(seconds * 10.0) as u64)
            .map(|i| (i as f64 * 0.1 + 0.03 + jitter.next(), i * 5))
            .collect();
        arrivals.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (at, tick) in arrivals {
            clock.on_snapshot(tick, at, at);
            out.push((at, clock.delay_s(at), clock.rate()));
        }
        out
    }

    /// A client clock that drops 0.75 s at every 3rd second (long frames,
    /// spec 6.2.1 N12): with the drop handed to the clock the delay stays
    /// at the LAN's 120 ms; without it every drop shows as a faster server
    /// and the delay grows far beyond its 300 ms bound.
    #[test]
    fn a_dropping_client_clock_keeps_the_delay() {
        for told in [false, true] {
            let mut c = PlaybackClock::default();
            let mut dropped = 0.0;
            let mut worst: f64 = 0.0;
            for i in 1..=300u64 {
                let real = i as f64 * 0.1 + 0.03;
                if i % 30 == 0 {
                    dropped += 0.75;
                    if told {
                        c.shift_clock(0.75);
                    }
                }
                let at = real - dropped;
                c.on_snapshot(i * 5, at, at);
                if i > 50 {
                    worst = worst.max(c.delay_s(at));
                }
            }
            if told {
                assert!(worst < 0.13, "{worst}");
            } else {
                assert!(worst > 0.3, "{worst}");
            }
        }
    }

    /// The browser's start over a jittery link (6.2.1 N12, measured over
    /// the relay): for 12 s every snapshot is read 0.5 s late (a busy
    /// page), then on time with ±40 ms. The fastest arrival moves 0.5 s
    /// earlier, the present with it; the playback, held by the jitter's
    /// rising p95 from shrinking, stayed 0.8 s behind. Beyond the 300 ms
    /// bound it now catches up at the full 5 %: back within the bound in
    /// 15 s, never by a step.
    #[test]
    fn a_delay_beyond_its_bound_comes_back_at_the_full_rate() {
        let mut c = PlaybackClock::default();
        let mut j = Jitter::new(3, 0.040);
        let mut last_p = f64::NEG_INFINITY;
        let mut at_end = 0.0;
        let mut arrivals: Vec<(f64, u64)> = (1..=400u64)
            .map(|i| {
                let t = i as f64 * 0.1;
                let late = if t < 12.0 { 0.5 } else { 0.0 };
                (t + 0.05 + late + j.next(), i)
            })
            .collect();
        arrivals.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (at, i) in arrivals {
            let t = i as f64 * 0.1;
            c.on_snapshot(i * 5, at, at);
            let p = c.playback_s(at);
            assert!(p >= last_p - 1e-9, "the playback never runs back");
            last_p = p;
            if t > 30.0 {
                at_end = c.delay_s(at).max(at_end);
            }
        }
        assert!(at_end <= MAX_DELAY_S + 0.02, "{at_end}");
    }

    #[test]
    fn a_lan_stays_at_120_ms() {
        let mut c = PlaybackClock::default();
        let out = ride(&mut Jitter::new(1, 0.001), 60.0, &mut c);
        for (t, d, _) in &out[20..] {
            assert!((d - 0.12).abs() < 0.007, "{t}: {d}");
        }
        // The playback runs at the server's pace.
        let (p1, p2) = (c.playback_s(100.0), c.playback_s(101.0));
        assert!((p2 - p1 - 1.0).abs() < 0.03);
    }

    /// 80 ± 40 ms: the delay grows to interval + p95 + 20 ms (~0.2 s),
    /// never steps, and the playback never runs more than 5 % off.
    #[test]
    fn the_delay_follows_the_jitter_without_steps() {
        let mut c = PlaybackClock::default();
        let out = ride(&mut Jitter::new(7, 0.040), 60.0, &mut c);
        let (_, d, _) = out.last().unwrap();
        assert!((0.18..0.22).contains(d), "{d}");
        assert!((0.18..0.22).contains(&c.target_s()));
        for w in out.windows(2) {
            assert!((w[1].2 - 1.0).abs() <= MAX_RATE + 1e-9, "{w:?}");
            // The playback's position never jumps: it is continuous by
            // construction; the delay moves only by the rate and the
            // estimate.
        }
        let mut last = c.playback_s(0.0);
        for i in 1..1000 {
            let p = c.playback_s(f64::from(i) * 0.016);
            assert!(p > last);
            last = p;
        }
    }

    /// The link calms down: after 10 s without a reason to grow the delay
    /// shrinks at 2 %, back to 120 ms.
    #[test]
    fn the_delay_shrinks_slowly_when_the_link_calms() {
        let mut c = PlaybackClock::default();
        ride(&mut Jitter::new(3, 0.08), 30.0, &mut c);
        let high = c.delay_s(30.1);
        assert!(high > 0.2, "{high}");
        // A clean link from here on (the same lead as the fastest).
        let mut out = Vec::new();
        for i in 301..=900u64 {
            let at = i as f64 * 0.1 + 0.03 - 0.08;
            c.on_snapshot(i * 5, at, at);
            out.push((at, c.delay_s(at), c.rate()));
        }
        assert!(out.iter().all(|(_, _, r)| *r <= 1.0 + SHRINK_RATE + 1e-9));
        let (_, end, _) = out.last().unwrap();
        assert!((end - 0.12).abs() < 0.005, "{end}");
        // Not before 10 s.
        let early = out.iter().find(|(t, ..)| *t > 33.0).unwrap();
        assert!(early.1 > high - 0.03, "{early:?}");
    }

    /// A new session (ticks from 0 again): the playback starts again.
    #[test]
    fn a_new_clock_restarts_the_playback() {
        let mut c = PlaybackClock::default();
        for i in 1..=100u64 {
            c.on_snapshot(10_000 + i * 5, i as f64 * 0.1, i as f64 * 0.1);
        }
        assert!(c.playback_tick(10.0) > 10_000.0);
        c.on_snapshot(5, 10.1, 10.1);
        let p = c.playback_tick(10.1);
        assert!((p - (5.0 - 6.0)).abs() < 0.5, "{p}");
    }

    #[test]
    fn faster_snapshots_allow_70_ms() {
        let mut c = PlaybackClock::default();
        c.set_rate_hz(25.0);
        for i in 1..=200u64 {
            let at = i as f64 * 0.04;
            c.on_snapshot(i * 2, at, at);
        }
        assert!((c.target_s() - 0.07).abs() < 0.011, "{}", c.target_s());
    }

    /// A drop: a rate off 1 is held for a second only, then the clocks run
    /// at real time (25 s at 2 % would be half a second).
    #[test]
    fn a_silent_link_runs_at_real_time() {
        assert_eq!(ran(0.5, 1.02), 0.5 * 1.02);
        assert!((ran(25.0, 1.02) - 25.02).abs() < 1e-9);
        assert!((ran(25.0, 0.95) - 24.95).abs() < 1e-9);
    }
}
