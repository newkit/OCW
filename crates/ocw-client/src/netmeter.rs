//! The network as the rider sees it (spec 6.2.1 N12): the numbers of the
//! on-screen overlay (`net.overlay`, setting `display.net_overlay`) and of
//! the runs over the UDP relay with the network profiles (11.4.2 S8).
//!
//! Pure and wasm-safe: the client hands it every snapshot's arrival (its
//! server tick and the time it came), every drawn frame (each other
//! rider's drawn distance and speed) and every own correction; it keeps
//!
//! - **the link** over the last [`WINDOW_S`]: snapshots lost (server ticks
//!   that never came, counted by the snapshot interval), the jitter (the
//!   mean change of the transit time from one snapshot to the next, as
//!   RFC 3550 measures it, without its smoothing), the age of the newest
//!   snapshot;
//! - **the others as drawn** since the start (after [`WARMUP_S`]): the
//!   largest and the p99 jump – how far a rider moved in a frame beyond
//!   its own movement (`|step − speed · dt|`, the measure of the 6.2.1
//!   *Pass / fail* table and of `net_tests`) –, the frames in which a
//!   rider stood although its drawn speed said it rides (a stop), and the
//!   drawn speed against what its steps show (p99, %);
//! - **the own rider**: the corrections a snapshot made (above
//!   [`LARGE_CORRECTION_M`] counted), the largest and the last;
//! - **the inputs**: the newest sample seq the server applied and how
//!   many it never got (`RiderUpdate.inputs_missed`).
//!
//! The percentiles come from fixed histograms: no allocation per frame.

use std::collections::{BTreeMap, VecDeque};

use ocw_core::RiderId;

/// The link's numbers are taken over this window (s).
pub const WINDOW_S: f64 = 10.0;
/// Frames of the first seconds after joining are not counted (s): the
/// join, the first snapshots, the delay finding its size.
pub const WARMUP_S: f64 = 5.0;
/// The playback delay counts from this long after the first frame (s):
/// its window of arrivals (10 s) then holds only the link's, not the
/// start's (`net_tests` measures it the same way).
pub const DELAY_WARMUP_S: f64 = 15.0;
/// The drawn speed is taken over this window (s; the ride measures' 0.1
/// s, 11.4.2 S1): per frame, uneven frame times show as speed.
pub const SPEED_WINDOW_S: f64 = 0.1;
/// … for riders at least this fast (m/s).
const SPEED_MIN: f64 = 3.0;
/// An own correction above this is a large one (m; 11.4.2's rule).
pub const LARGE_CORRECTION_M: f64 = 0.25;
/// A rider whose drawn speed is above this and who did not move in a
/// frame stood (m/s).
const STOP_SPEED: f64 = 1.0;
/// Jumps are kept in buckets of 1 cm up to 5 m.
const JUMP_BUCKET_M: f64 = 0.01;
const JUMP_BUCKETS: usize = 500;
/// The drawn speed's difference in buckets of 0.5 % up to 100 %.
const SPEED_BUCKET: f64 = 0.5;
const SPEED_BUCKETS: usize = 200;

#[derive(Debug, Clone)]
struct Histogram {
    width: f64,
    counts: Vec<u32>,
    n: u64,
}

impl Histogram {
    fn new(width: f64, buckets: usize) -> Self {
        Self {
            width,
            counts: vec![0; buckets],
            n: 0,
        }
    }

    fn add(&mut self, x: f64) {
        let i = ((x.max(0.0) / self.width) as usize).min(self.counts.len() - 1);
        self.counts[i] += 1;
        self.n += 1;
    }

    /// The upper edge of the bucket below which a share `q` lies.
    fn percentile(&self, q: f64) -> f64 {
        if self.n == 0 {
            return 0.0;
        }
        let rank = (q * self.n as f64).ceil().max(1.0) as u64;
        let mut seen = 0;
        for (i, c) in self.counts.iter().enumerate() {
            seen += u64::from(*c);
            if seen >= rank {
                return (i + 1) as f64 * self.width;
            }
        }
        self.counts.len() as f64 * self.width
    }
}

/// The measure (see the module docs).
#[derive(Debug, Clone)]
pub struct NetMeter {
    /// Arrivals of the last [`WINDOW_S`]: (arrival time, server tick).
    arrivals: VecDeque<(f64, u64)>,
    /// The server ticks between two snapshots (5 at 10 Hz).
    ticks_per_snapshot: u64,
    first_frame_s: Option<f64>,
    last_frame_s: f64,
    /// Each other rider's last drawn distance and its time.
    prev: BTreeMap<RiderId, (f64, f64)>,
    /// When a rider began to stand (a stop).
    standing: BTreeMap<RiderId, f64>,
    jumps: Histogram,
    speed_dev: Histogram,
    /// Each other rider's speed window: start time, distance, the sum of
    /// the drawn speeds and their count.
    speed_win: BTreeMap<RiderId, (f64, f64, f64, u32)>,
    pub max_jump_m: f64,
    /// When the largest jump came (s on the client's clock).
    pub max_jump_at_s: f64,
    pub frames: u64,
    pub stop_frames: u64,
    pub longest_stop_s: f64,
    /// The longest any other rider was guessed beyond its data (s).
    pub guessed_max_s: f64,
    /// The playback delay's largest value (ms, after the warm-up).
    pub delay_max_ms: f64,
    /// When the delay was largest (s on the client's clock).
    pub delay_max_at_s: f64,
    /// Own corrections: counted, above [`LARGE_CORRECTION_M`], the
    /// largest and the last (m).
    pub corrections: u64,
    pub large_corrections: u64,
    pub max_correction_m: f64,
    pub last_correction_m: f64,
    /// The newest sample seq the server applied, and those it never got.
    pub inputs_applied: u32,
    pub inputs_missed: u32,
    /// Snapshots counted (arrivals, also reordered ones).
    pub snapshots: u64,
}

impl Default for NetMeter {
    fn default() -> Self {
        Self {
            arrivals: VecDeque::new(),
            ticks_per_snapshot: 5,
            first_frame_s: None,
            last_frame_s: 0.0,
            prev: BTreeMap::new(),
            standing: BTreeMap::new(),
            jumps: Histogram::new(JUMP_BUCKET_M, JUMP_BUCKETS),
            speed_dev: Histogram::new(SPEED_BUCKET, SPEED_BUCKETS),
            speed_win: BTreeMap::new(),
            max_jump_m: 0.0,
            max_jump_at_s: 0.0,
            frames: 0,
            stop_frames: 0,
            longest_stop_s: 0.0,
            guessed_max_s: 0.0,
            delay_max_ms: 0.0,
            delay_max_at_s: 0.0,
            corrections: 0,
            large_corrections: 0,
            max_correction_m: 0.0,
            last_correction_m: 0.0,
            inputs_applied: 0,
            inputs_missed: 0,
            snapshots: 0,
        }
    }
}

/// The link over the last [`WINDOW_S`].
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize)]
pub struct LinkWindow {
    /// Snapshots lost (0 – 1).
    pub loss: f64,
    /// The jitter (ms).
    pub jitter_ms: f64,
    /// Snapshots in the window.
    pub snapshots: usize,
}

impl NetMeter {
    /// The server's snapshot rate (Hz; from the Welcome).
    pub fn set_rate_hz(&mut self, hz: f64) {
        let ticks = (1.0 / (hz.max(1.0) * ocw_core::SIM_DT)).round();
        self.ticks_per_snapshot = (ticks as u64).max(1);
    }

    /// A new session: the link's window starts again (the totals stay).
    pub fn new_session(&mut self) {
        self.arrivals.clear();
        self.prev.clear();
        self.standing.clear();
    }

    /// A snapshot of server tick `tick` came at `at_s` (also an older,
    /// reordered one: it was not lost).
    pub fn on_snapshot(&mut self, tick: u64, at_s: f64) {
        self.snapshots += 1;
        if self
            .arrivals
            .back()
            .is_some_and(|(_, t)| tick + 20 * self.ticks_per_snapshot < *t)
        {
            // A new server clock (a rejoin, a restarted server).
            self.arrivals.clear();
        }
        self.arrivals.push_back((at_s, tick));
        while self
            .arrivals
            .front()
            .is_some_and(|(t, _)| *t < at_s - WINDOW_S)
        {
            self.arrivals.pop_front();
        }
    }

    /// The client's clock dropped `dropped_s` (a long frame): the kept
    /// arrivals move to the new clock (no jitter from it).
    pub fn shift_clock(&mut self, dropped_s: f64) {
        for (at, _) in &mut self.arrivals {
            *at -= dropped_s;
        }
        for (at, _) in self.prev.values_mut() {
            *at -= dropped_s;
        }
        for (at, ..) in self.speed_win.values_mut() {
            *at -= dropped_s;
        }
    }

    /// The age of the newest snapshot at `now_s` (s).
    pub fn snapshot_age_s(&self, now_s: f64) -> Option<f64> {
        self.arrivals
            .iter()
            .map(|(t, _)| *t)
            .reduce(f64::max)
            .map(|t| (now_s - t).max(0.0))
    }

    /// Loss and jitter over the window.
    pub fn window(&self) -> LinkWindow {
        let n = self.arrivals.len();
        if n < 2 {
            return LinkWindow {
                snapshots: n,
                ..LinkWindow::default()
            };
        }
        let mut ticks: Vec<u64> = self.arrivals.iter().map(|(_, t)| *t).collect();
        ticks.sort_unstable();
        ticks.dedup();
        let span = ticks[ticks.len() - 1] - ticks[0];
        let expected = span / self.ticks_per_snapshot + 1;
        let loss = 1.0 - ticks.len() as f64 / expected.max(1) as f64;
        // RFC 3550: the change of the transit time between two snapshots
        // in arrival order.
        let mut sum = 0.0;
        let mut count = 0u32;
        let mut prev: Option<f64> = None;
        for (at, tick) in &self.arrivals {
            let transit = at - *tick as f64 * ocw_core::SIM_DT;
            if let Some(p) = prev {
                sum += (transit - p).abs();
                count += 1;
            }
            prev = Some(transit);
        }
        LinkWindow {
            loss: loss.clamp(0.0, 1.0),
            jitter_ms: sum / f64::from(count.max(1)) * 1000.0,
            snapshots: n,
        }
    }

    /// The own rider's update: the newest seq the server applied and the
    /// inputs it never got.
    pub fn on_own_update(&mut self, last_input_seq: u32, inputs_missed: u32) {
        self.inputs_applied = self.inputs_applied.max(last_input_seq);
        self.inputs_missed = inputs_missed;
    }

    /// A snapshot moved the own prediction by `m` (m).
    pub fn on_correction(&mut self, m: f64) {
        let m = m.abs();
        self.corrections += 1;
        self.last_correction_m = m;
        if self.counting_since_join() {
            self.max_correction_m = self.max_correction_m.max(m);
            if m > LARGE_CORRECTION_M {
                self.large_corrections += 1;
            }
        }
    }

    fn counting_since_join(&self) -> bool {
        self.frames > 0
    }

    /// One drawn frame at `now_s`: every other rider's drawn distance and
    /// speed (m, m/s), the playback delay and the longest guess.
    pub fn frame(
        &mut self,
        now_s: f64,
        others: &[(RiderId, f64, f64)],
        delay_s: f64,
        guessed_s: f64,
    ) {
        let first = *self.first_frame_s.get_or_insert(now_s);
        self.last_frame_s = now_s;
        let count = now_s - first >= WARMUP_S;
        self.prev
            .retain(|id, _| others.iter().any(|(o, _, _)| o == id));
        self.standing
            .retain(|id, _| others.iter().any(|(o, _, _)| o == id));
        self.speed_win
            .retain(|id, _| others.iter().any(|(o, _, _)| o == id));
        if count {
            self.frames += 1;
        }
        if now_s - first >= DELAY_WARMUP_S && delay_s * 1000.0 > self.delay_max_ms {
            self.delay_max_ms = delay_s * 1000.0;
            self.delay_max_at_s = now_s;
        }
        if count {
            self.guessed_max_s = self.guessed_max_s.max(guessed_s);
        }
        for &(id, d, v) in others {
            // The drawn speed over 0.1 s against the speed it is drawn
            // with (6.2.1: within 10 % at p99).
            let w = self.speed_win.entry(id).or_insert((now_s, d, 0.0, 0));
            if now_s - w.0 >= SPEED_WINDOW_S && w.3 > 0 {
                let sent = w.2 / f64::from(w.3);
                if count && sent > SPEED_MIN && now_s - w.0 <= 0.5 {
                    let drawn = (d - w.1) / (now_s - w.0);
                    self.speed_dev.add(((drawn - sent) / sent).abs() * 100.0);
                }
                *w = (now_s, d, 0.0, 0);
            } else {
                w.2 += v;
                w.3 += 1;
            }
            let Some((t, p)) = self.prev.insert(id, (now_s, d)) else {
                continue;
            };
            let dt = now_s - t;
            if !count || dt <= 1e-6 || dt > 0.5 {
                continue;
            }
            let step = d - p;
            let jump = (step - v * dt).abs();
            self.jumps.add(jump);
            if jump > self.max_jump_m {
                self.max_jump_m = jump;
                self.max_jump_at_s = now_s;
            }
            if step.abs() < 1e-6 && v > STOP_SPEED {
                self.stop_frames += 1;
                let since = *self.standing.entry(id).or_insert(t);
                self.longest_stop_s = self.longest_stop_s.max(now_s - since);
            } else {
                self.standing.remove(&id);
            }
        }
    }

    /// The time the frames were counted (s, after the warm-up).
    pub fn counted_s(&self) -> f64 {
        self.first_frame_s
            .map_or(0.0, |f| (self.last_frame_s - f - WARMUP_S).max(0.0))
    }

    /// The jump below which 99 % of the others' frames lie (m).
    pub fn p99_jump_m(&self) -> f64 {
        self.jumps.percentile(0.99)
    }

    /// The drawn speed's difference from the steps at p99 (%).
    pub fn p99_speed_dev_pct(&self) -> f64 {
        self.speed_dev.percentile(0.99)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lost and late snapshots show as loss and jitter; an even stream
    /// shows none.
    #[test]
    fn loss_and_jitter_over_the_window() {
        let mut m = NetMeter::default();
        for i in 0..100u64 {
            m.on_snapshot(i * 5, i as f64 * 0.1 + 0.05);
        }
        let w = m.window();
        assert!(w.loss.abs() < 1e-9 && w.jitter_ms < 1e-6, "{w:?}");
        assert!((m.snapshot_age_s(9.95).unwrap() - 0.0).abs() < 1e-9);
        // Every 10th lost, every other one 20 ms late.
        let mut m = NetMeter::default();
        for i in 0..100u64 {
            if i % 10 == 3 {
                continue;
            }
            let late = if i % 2 == 0 { 0.02 } else { 0.0 };
            m.on_snapshot(i * 5, i as f64 * 0.1 + 0.05 + late);
        }
        let w = m.window();
        assert!((w.loss - 0.1).abs() < 0.02, "{w:?}");
        assert!((w.jitter_ms - 20.0).abs() < 3.0, "{w:?}");
        // A reordered one is not a loss.
        let mut m = NetMeter::default();
        for i in [0u64, 1, 3, 2, 4, 5] {
            m.on_snapshot(i * 5, i as f64 * 0.1);
        }
        assert_eq!(m.window().loss, 0.0);
    }

    /// A rider riding steadily jumps by nothing; a step of 0.4 m in one
    /// frame is the largest jump; a rider standing while its speed says
    /// it rides is a stop; the warm-up is not counted.
    #[test]
    fn jumps_and_stops_of_the_others() {
        let mut m = NetMeter::default();
        let dt = 1.0 / 60.0;
        let mut d = 0.0;
        for i in 0..1200 {
            let t = f64::from(i) * dt;
            d += 10.0 * dt;
            if i == 100 {
                // In the warm-up: not counted.
                d += 3.0;
            }
            if i == 600 {
                d += 0.4;
            }
            // Frames 800 – 829: standing although "10 m/s".
            if (800..830).contains(&i) {
                d -= 10.0 * dt;
            }
            m.frame(t, &[(RiderId(4), d, 10.0)], 0.15, 0.0);
        }
        assert!((m.max_jump_m - 0.4).abs() < 1e-6, "{}", m.max_jump_m);
        assert!(m.p99_jump_m() <= 0.17, "{}", m.p99_jump_m());
        assert_eq!(m.stop_frames, 30);
        assert!(
            (m.longest_stop_s - 0.5).abs() < 0.02,
            "{}",
            m.longest_stop_s
        );
        assert!((m.delay_max_ms - 150.0).abs() < 1e-9);
        assert!((899..=901).contains(&m.frames), "{}", m.frames);
    }

    /// The drawn speed over 0.1 s: a steady rider at uneven frames is
    /// within 1 %; one drawn 20 % faster than its speed says is seen.
    #[test]
    fn the_drawn_speed_over_a_tenth_of_a_second() {
        for (factor, lo, hi) in [(1.0, 0.0, 1.0), (1.2, 19.0, 21.0)] {
            let mut m = NetMeter::default();
            let (mut t, mut d) = (0.0, 0.0);
            for i in 0..1500 {
                let dt = if i % 3 == 0 { 0.03 } else { 0.01 };
                t += dt;
                d += 10.0 * factor * dt;
                m.frame(t, &[(RiderId(2), d, 10.0)], 0.12, 0.0);
            }
            let p = m.p99_speed_dev_pct();
            assert!((lo..=hi).contains(&p), "{factor}: {p}");
        }
    }

    #[test]
    fn corrections_and_inputs() {
        let mut m = NetMeter::default();
        m.on_correction(0.5);
        // Before the first counted frame: not a large one.
        assert_eq!(m.large_corrections, 0);
        for i in 0..400 {
            m.frame(f64::from(i) / 60.0, &[], 0.12, 0.0);
        }
        m.on_correction(-0.3);
        m.on_correction(0.01);
        assert_eq!((m.corrections, m.large_corrections), (3, 1));
        assert!((m.max_correction_m - 0.3).abs() < 1e-9);
        assert!((m.last_correction_m - 0.01).abs() < 1e-9);
        m.on_own_update(40, 2);
        m.on_own_update(38, 3);
        assert_eq!((m.inputs_applied, m.inputs_missed), (40, 3));
    }
}
