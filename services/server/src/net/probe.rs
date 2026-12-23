//! Asking at a steady pace whether a silent path is back (spec 6.2
//! *After a drop*).
//!
//! While a network drop lasts, nothing is acknowledged. After a few
//! packets QUIC's congestion window is full, and from then on only its
//! loss probes go out – and their timer doubles each time (RFC 9002
//! 6.2.1), so after a drop of N seconds the next one is up to N seconds
//! away. Snapshots and inputs wait for it, and so does a keep-alive.
//!
//! [`ProbingConfig`] wraps the congestion controller (quinn's public
//! `Controller` trait). It leaves everything to the wrapped one, with one
//! exception: when the path has acknowledged nothing for
//! [`PROBE_EVERY`] (at least two round trips), the window lets about one
//! more packet out, whatever is in flight. What waits to be sent is that
//! packet: a snapshot or an input. Its acknowledgement tells QUIC what was
//! lost, which empties the window, and everything goes on.
//!
//! - *Normal ride:* the window is never full, so nothing changes.
//! - *Congested link:* acknowledgements still come, each one starts the
//!   wait again, and the wrapped controller decides alone.
//! - *Dead path:* at most one or two packets per [`PROBE_EVERY`], less
//!   than a ride sends, until the idle timeout ends the connection.
//!
//! **Peers without this** (apps up to 0.2.16). Two things in quinn hold
//! such a peer back once *it* is full: it sends no acknowledgement while
//! data waits, and the first packet it hears acknowledges what it sent
//! before the drop – it takes that for a round trip as long as the drop,
//! and its own next probe is then about 1.1 drop lengths away. After a
//! drop of more than about 13 s that is later than the idle timeout. So
//! such a peer is probed for [`OLDER_PEER_FOR`] only; in a longer drop
//! its own probe is waited for, and answered at once. Both sides say that
//! they probe in the Hello and the Welcome ([`peer_probes`]).

use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use quinn::congestion::{Controller, ControllerFactory, ControllerMetrics, CubicConfig};
use quinn_proto::RttEstimator;

/// How often a path that acknowledges nothing is asked.
pub const PROBE_EVERY: Duration = Duration::from_millis(400);

/// How long a silent path is asked when the peer does not do so itself
/// (see the module docs).
pub const OLDER_PEER_FOR: Duration = Duration::from_secs(10);

/// quinn's path MTU probes count as in flight but are not reported to the
/// controller: room for one (its largest default size).
const MTU_PROBE_BYTES: u64 = 1452;

/// The peer of `conn` probes a silent path too: ask it however long the
/// silence lasts.
pub fn peer_probes(conn: &quinn::Connection) {
    // A copy of the controller, sharing the flag.
    if let Ok(c) = conn.congestion_state().into_any().downcast::<Probing>() {
        c.peer_probes.store(true, Ordering::Relaxed);
    }
}

/// Builds [`Probing`] controllers around those of `inner`.
pub struct ProbingConfig<F = CubicConfig> {
    inner: Arc<F>,
}

impl Default for ProbingConfig {
    /// Around Cubic, quinn's default.
    fn default() -> Self {
        Self {
            inner: Arc::new(CubicConfig::default()),
        }
    }
}

impl<F: ControllerFactory + Send + Sync + 'static> ControllerFactory for ProbingConfig<F> {
    fn build(self: Arc<Self>, now: Instant, current_mtu: u16) -> Box<dyn Controller> {
        Box::new(Probing {
            inner: self.inner.clone().build(now, current_mtu),
            mtu: u64::from(current_mtu),
            in_flight: 0,
            every: PROBE_EVERY,
            last: now,
            heard: now,
            peer_probes: Arc::default(),
        })
    }
}

/// A congestion controller that lets a packet out now and then on a path
/// that has gone silent (see the module docs).
struct Probing {
    inner: Box<dyn Controller>,
    mtu: u64,
    /// Bytes in flight: exact after acknowledgements, an upper bound in
    /// between (packets with acknowledgements alone are counted too).
    in_flight: u64,
    /// [`PROBE_EVERY`], or two round trips if that is longer.
    every: Duration,
    /// The last acknowledgement, or the last packet let out since.
    last: Instant,
    /// The last acknowledgement.
    heard: Instant,
    /// Set by [`peer_probes`]; shared with the connection's other paths.
    peer_probes: Arc<AtomicBool>,
}

impl Probing {
    fn due(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last) >= self.every
            && (self.peer_probes.load(Ordering::Relaxed)
                || now.saturating_duration_since(self.heard) < OLDER_PEER_FOR)
    }

    fn window_at(&self, now: Instant) -> u64 {
        let window = self.inner.window();
        if self.due(now) {
            // quinn sends while in flight + one full packet < window.
            window.max(self.in_flight + self.mtu + MTU_PROBE_BYTES + 1)
        } else {
            window
        }
    }

    fn acked_at(&mut self, now: Instant) {
        self.last = self.last.max(now);
        self.heard = now;
    }

    fn sent_at(&mut self, now: Instant, bytes: u64) {
        self.in_flight += bytes;
        if self.due(now) {
            self.last = now;
        }
    }
}

impl Controller for Probing {
    fn on_sent(&mut self, now: Instant, bytes: u64, last_packet_number: u64) {
        // The clock `window` read, not the slightly older `now`: a window
        // that was open is then always seen as used.
        self.sent_at(Instant::now(), bytes);
        self.inner.on_sent(now, bytes, last_packet_number);
    }

    fn on_ack(
        &mut self,
        now: Instant,
        sent: Instant,
        bytes: u64,
        app_limited: bool,
        rtt: &RttEstimator,
    ) {
        self.acked_at(now);
        // The shortest round trip: the first one after a drop is measured
        // as long as the drop.
        self.every = PROBE_EVERY.max(2 * rtt.min());
        self.inner.on_ack(now, sent, bytes, app_limited, rtt);
    }

    fn on_end_acks(
        &mut self,
        now: Instant,
        in_flight: u64,
        app_limited: bool,
        largest_packet_num_acked: Option<u64>,
    ) {
        self.in_flight = in_flight;
        self.inner
            .on_end_acks(now, in_flight, app_limited, largest_packet_num_acked);
    }

    fn on_congestion_event(
        &mut self,
        now: Instant,
        sent: Instant,
        is_persistent_congestion: bool,
        lost_bytes: u64,
    ) {
        self.in_flight = self.in_flight.saturating_sub(lost_bytes);
        self.inner
            .on_congestion_event(now, sent, is_persistent_congestion, lost_bytes);
    }

    fn on_mtu_update(&mut self, new_mtu: u16) {
        self.mtu = u64::from(new_mtu);
        self.inner.on_mtu_update(new_mtu);
    }

    fn window(&self) -> u64 {
        self.window_at(Instant::now())
    }

    fn metrics(&self) -> ControllerMetrics {
        self.inner.metrics()
    }

    /// quinn clones the controller for a new path (the peer's address
    /// changed), on which nothing is in flight yet.
    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(Self {
            inner: self.inner.clone_box(),
            in_flight: 0,
            peer_probes: self.peer_probes.clone(),
            ..*self
        })
    }

    fn initial_window(&self) -> u64 {
        self.inner.initial_window()
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MTU: u64 = 1200;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// A controller made at `now` whose window is filled right away.
    fn full(now: Instant) -> Probing {
        let mut c = Probing {
            inner: Arc::new(CubicConfig::default()).build(now, MTU as u16),
            mtu: MTU,
            in_flight: 0,
            every: PROBE_EVERY,
            last: now,
            heard: now,
            peer_probes: Arc::new(AtomicBool::new(true)),
        };
        while may_send(&c, now) {
            c.sent_at(now, MTU);
        }
        c
    }

    /// quinn's rule for sending another packet.
    fn may_send(c: &Probing, now: Instant) -> bool {
        c.in_flight + MTU < c.window_at(now)
    }

    #[test]
    fn a_silent_path_is_asked_at_a_steady_pace_however_long_it_is_silent() {
        let t0 = Instant::now();
        let mut c = full(t0);
        let mut asked = Vec::new();
        let mut packets = 0;
        // A snapshot waits every 100 ms, for the 30 s of the idle timeout.
        for tick in 1..=300 {
            let now = t0 + ms(100 * tick);
            if may_send(&c, now) {
                asked.push(100 * tick);
                while may_send(&c, now) {
                    c.sent_at(now, MTU);
                    packets += 1;
                }
            }
        }
        assert_eq!(asked[0], 400);
        assert!(asked.windows(2).all(|w| w[1] - w[0] == 400), "{asked:?}");
        assert_eq!(packets, 75, "one full packet each time");
    }

    #[test]
    fn a_peer_that_does_not_probe_is_asked_for_ten_seconds_and_once_heard_again() {
        let t0 = Instant::now();
        let mut c = full(t0);
        c.peer_probes = Arc::default();
        assert!(may_send(&c, t0 + ms(9_900)));
        assert!(!may_send(&c, t0 + ms(10_000)));
        assert!(!may_send(&c, t0 + ms(29_000)));
        // Its own probe came through, acknowledging an old packet.
        c.acked_at(t0 + ms(22_000));
        assert!(may_send(&c, t0 + ms(22_400)));
    }

    #[test]
    fn acknowledgements_leave_the_window_to_the_wrapped_controller() {
        let t0 = Instant::now();
        let mut c = full(t0);
        // Acknowledged every 300 ms while the window stays full.
        for k in 1..=100 {
            let now = t0 + ms(300 * k);
            assert_eq!(c.window_at(now), c.inner.window(), "at {k}");
            c.acked_at(now);
        }
    }

    #[test]
    fn a_window_with_room_stays_as_it_is_after_a_pause() {
        let t0 = Instant::now();
        let c = Probing {
            in_flight: 0,
            ..full(t0)
        };
        // Nothing sent for a minute, then a lot at once: no larger burst.
        assert_eq!(c.window_at(t0 + ms(60_000)), c.inner.window());
    }

    #[test]
    fn a_long_round_trip_waits_two_of_them() {
        let t0 = Instant::now();
        let mut c = full(t0);
        c.every = PROBE_EVERY.max(2 * ms(600));
        assert!(!may_send(&c, t0 + ms(1199)));
        assert!(may_send(&c, t0 + ms(1200)));
    }

    #[test]
    fn the_loss_report_and_a_new_path_empty_the_bytes_in_flight() {
        let t0 = Instant::now();
        let mut c = full(t0);
        let before = c.in_flight;
        c.on_congestion_event(t0 + ms(500), t0, true, before - 100);
        assert_eq!(c.in_flight, 100);
        assert_eq!(c.window_at(t0), c.inner.window());
        assert_eq!(c.inner.window(), 2 * MTU, "the loss still counts as one");
        let new_path = full(t0).clone_box();
        assert_eq!(new_path.window(), full(t0).inner.window());
    }
}
