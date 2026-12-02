//! Ride smoothness (spec 11.4.2 S3): `ClientCore` against the in-memory
//! `GameServer` through a simulated network, on a fake frame clock (25,
//! 30, 60 fps, a jittery 45–75 fps, a clock with a 150 ms stall every
//! 10 s), measured with the ride measures of S1
//! ([`crate::motion::ride`]) and checked with their thresholds.
//!
//! The server ticks on its own clock at 50 Hz (7 ms out of phase, as the
//! desktop's server thread); its messages go through the down link –
//! snapshots as datagrams, the rest on the stream (`ocw_server::wire`) –
//! and the client's samples through the up link. A frame is the
//! desktop's: the messages that came since the last frame, the fixed
//! 50 Hz prediction steps, then the view at the frame's overstep.
//!
//! Rows that today's client does not meet are kept as documented
//! baselines (today's numbers, asserted not to get worse) next to the
//! goal tests, which are `#[ignore]`d with the 6.2.1 step that will make
//! them pass.

use super::*;
use crate::motion::ride::{RideLimits, RideMeasures, RideSample, RideTrack};

/// A one-way network path for encoded messages (the simulated network of
/// 11.4.2 S2 plugs in here).
pub(super) trait Pipe {
    /// `bytes` leave at `now_s`; `reliable`: on the stream (in order,
    /// never lost), else a datagram.
    fn send(&mut self, now_s: f64, bytes: Vec<u8>, reliable: bool);
    /// What has arrived by `now_s`, in arrival order, with the arrival
    /// time.
    fn poll(&mut self, now_s: f64) -> Vec<(f64, Vec<u8>)>;
}

/// A perfect path with a fixed one-way latency (0: the local server).
#[derive(Default)]
pub(super) struct Ideal {
    pub latency_s: f64,
    queue: std::collections::VecDeque<(f64, Vec<u8>)>,
}

impl Ideal {
    pub fn new(latency_s: f64) -> Self {
        Self {
            latency_s,
            queue: Default::default(),
        }
    }
}

impl Pipe for Ideal {
    fn send(&mut self, now_s: f64, bytes: Vec<u8>, _reliable: bool) {
        self.queue.push_back((now_s + self.latency_s, bytes));
    }

    fn poll(&mut self, now_s: f64) -> Vec<(f64, Vec<u8>)> {
        let mut out = Vec::new();
        while self
            .queue
            .front()
            .is_some_and(|(at, _)| *at <= now_s + 1e-12)
        {
            out.push(self.queue.pop_front().unwrap());
        }
        out
    }
}

/// The simulated network of 11.4.2 S2 / 6.2.1 (`ocw_server::netsim`).
impl Pipe for ocw_server::netsim::Link {
    fn send(&mut self, now_s: f64, bytes: Vec<u8>, reliable: bool) {
        let channel = if reliable {
            ocw_server::netsim::Channel::Stream
        } else {
            ocw_server::netsim::Channel::Datagram
        };
        ocw_server::netsim::Link::send(self, now_s, channel, bytes);
    }

    fn poll(&mut self, now_s: f64) -> Vec<(f64, Vec<u8>)> {
        self.receive(now_s)
    }
}

/// The frame clock of a test ride.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Clock {
    /// A fixed rate (fps).
    Fixed(f64),
    /// Between 45 and 75 fps, seeded.
    Jittery(u64),
    /// `fps`, with a 150 ms frame every 10 s.
    Stalls(f64),
}

impl Clock {
    fn frames(self, secs: f64) -> Vec<f64> {
        let mut seed = match self {
            Clock::Jittery(s) => s | 1,
            _ => 1,
        };
        let mut out = Vec::new();
        let mut t = 0.0;
        let mut next_stall = 10.0;
        while t < secs {
            let dt = match self {
                Clock::Fixed(hz) => 1.0 / hz,
                Clock::Jittery(_) => {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    1.0 / (45.0 + 30.0 * (seed % 10_000) as f64 / 10_000.0)
                }
                Clock::Stalls(hz) => {
                    if t >= next_stall {
                        next_stall += 10.0;
                        0.15
                    } else {
                        1.0 / hz
                    }
                }
            };
            out.push(dt);
            t += dt;
        }
        out
    }

    fn name(self) -> String {
        match self {
            Clock::Fixed(hz) => format!("{hz} fps"),
            Clock::Jittery(_) => "jittery 45-75 fps".into(),
            Clock::Stalls(hz) => format!("{hz} fps + 150 ms stalls"),
        }
    }
}

/// What a ride measured: the own rider and each other rider.
#[derive(Debug, Clone)]
pub(super) struct RideReport {
    pub own: RideMeasures,
    pub others: Vec<(RiderId, RideMeasures)>,
}

impl RideReport {
    /// The worst value of each measure over the other riders.
    pub fn others_worst(&self) -> RideMeasures {
        let mut w = RideMeasures::default();
        for (_, m) in &self.others {
            macro_rules! worst {
                ($($f:ident),*) => { $( w.$f = w.$f.max(m.$f); )* };
            }
            worst!(
                step_max_m,
                accel_p99,
                accel_max,
                accel_vs_truth_p99,
                jerk_p99,
                jerk_max,
                stopped_s,
                longest_stop_s,
                longest_extrapolation_s,
                catch_up_max_m,
                lateral_accel_p99,
                lateral_accel_max,
                lateral_jerk_p99,
                lateral_jerk_max,
                lateral_step_max_m,
                heading_excess_max,
                heading_accel_p99,
                heading_accel_max
            );
            w.steps_over_lan += m.steps_over_lan;
            w.steps_over_catch_up += m.steps_over_catch_up;
            w.frames += m.frames;
        }
        w
    }

    /// The rules broken: the own rider's and every other's, by name.
    pub fn broken(&self, own: RideLimits, others: RideLimits) -> Vec<String> {
        let mut out: Vec<String> = own
            .check(&self.own)
            .into_iter()
            .map(|b| format!("own: {b}"))
            .collect();
        for (id, m) in &self.others {
            out.extend(
                others
                    .check(m)
                    .into_iter()
                    .map(|b| format!("rider {}: {b}", id.0)),
            );
        }
        out
    }
}

/// A test ride (see the module docs).
pub(super) struct NetRide {
    pub bots: u32,
    pub free: bool,
    pub clock: Clock,
    pub seconds: f64,
    pub watts: f64,
    /// The client's arrival clock off: late-read snapshots taken as fresh
    /// (v5.40's bug, reintroduced for the regression check).
    pub v540_bug: bool,
    /// The own rider reconciled by the snapshot's age, as on a server
    /// without the input ack (spec 6.2.1 O2: older servers).
    pub by_age: bool,
}

impl Default for NetRide {
    fn default() -> Self {
        Self {
            bots: 4,
            free: false,
            clock: Clock::Fixed(60.0),
            seconds: 60.0,
            watts: 240.0,
            v540_bug: false,
            by_age: false,
        }
    }
}

/// The server's speed of `id` at `t` from its record (nearest earlier
/// tick).
fn truth_at(record: &BTreeMap<RiderId, Vec<(f64, f64)>>, id: RiderId, t: f64) -> Option<f64> {
    let v = record.get(&id)?;
    let i = v.partition_point(|(at, _)| *at <= t);
    v.get(i.checked_sub(1)?).map(|(_, s)| *s)
}

impl NetRide {
    /// Rides with `down` (server → client) and `up` (client → server)
    /// and measures after a 5 s warm-up.
    pub fn run(&self, down: &mut dyn Pipe, up: &mut dyn Pipe, down_latency_s: f64) -> RideReport {
        let mut h = if self.free {
            Harness::free(self.bots)
        } else {
            Harness::new(self.bots, false)
        };
        h.client.v540_bug = self.v540_bug;
        // Join and settle on a perfect link (the welcome, the paths).
        h.ride(self.watts, 2.0);
        if self.by_age {
            h.client.sync.input_ack = false;
        }
        let mut t = h.time_s;
        let mut server_clock = t + 0.007;
        let mut acc = 0.0;
        let mut last_sample = t;
        let mut own = RideTrack::default();
        let mut others: BTreeMap<RiderId, RideTrack> = BTreeMap::new();
        let mut truth: BTreeMap<RiderId, Vec<(f64, f64)>> = BTreeMap::new();
        let own_id = h.client.rider_id().expect("joined");
        for dt in self.clock.frames(self.seconds) {
            t += dt;
            h.time_s = t;
            // The server on its own clock: what came up, a tick, what goes
            // down.
            while server_clock <= t {
                let at = server_clock;
                for (_, m) in up.poll(at) {
                    for reply in h.server.handle(h.conn, &m) {
                        down.send(at, reply, true);
                    }
                }
                for m in h.server.tick() {
                    let datagram = ocw_server::wire::server_unreliable(&m);
                    down.send(at, m, !datagram);
                }
                for (c, m) in h.server.take_directed() {
                    if c == h.conn {
                        let datagram = ocw_server::wire::server_unreliable(&m);
                        down.send(at, m, !datagram);
                    }
                }
                let s = h.server.session();
                for id in s.bots().into_iter().chain([own_id]) {
                    if let Some(st) = s.rider_state(id) {
                        truth.entry(id).or_default().push((at, st.speed));
                    }
                }
                server_clock += ocw_core::SIM_DT;
            }
            // PreUpdate: the messages that came since the last frame.
            for (_, m) in down.poll(t) {
                let before = h.client.stats().snapshots;
                h.receive(&m);
                if h.client.stats().snapshots > before {
                    own.correction(t, h.client.prediction_error());
                }
            }
            if t - last_sample >= 0.25 {
                last_sample = t;
                if let Some(s) = h.client.on_device_event(power(self.watts, t)) {
                    up.send(t, s, false);
                }
            }
            // FixedUpdate: the prediction.
            acc += dt;
            while acc >= ocw_core::SIM_DT - 1e-9 {
                h.client.predict_step();
                acc -= ocw_core::SIM_DT;
            }
            // Update: a sample when none went for 100 ms (spec 6.2.1 O1,
            // as the apps' `send_steer`).
            if let Some(s) = h.client.heartbeat() {
                up.send(t, s, false);
            }
            // Update: the frame's view.
            let all = h.client.view(t, acc.max(0.0) / ocw_core::SIM_DT);
            for v in &all {
                let track: &dyn Track = match (&h.client.free, v.is_local) {
                    (Some(_), true) => h.client.track(),
                    (Some(f), false) => match f.others.get(&v.id) {
                        Some(p) => &**p,
                        None => continue,
                    },
                    (None, _) => &h.client.route,
                };
                let p = track.sample(v.state.distance);
                let bearing = p.direction[1].atan2(p.direction[0]);
                // Others are drawn in the past: the delay and the path.
                let delay = if v.is_local {
                    0.0
                } else {
                    INTERPOLATION_DELAY_S + down_latency_s
                };
                let sample = RideSample {
                    at_s: t,
                    distance: v.state.distance,
                    lateral: v.state.lateral_offset,
                    heading: bearing + v.state.heading,
                    curvature: track.curvature(v.state.distance),
                    truth_speed: truth_at(&truth, v.id, t - delay),
                    extrapolated: false,
                    jump: false,
                };
                if v.is_local {
                    own.push(sample);
                } else {
                    others.entry(v.id).or_default().push(sample);
                }
            }
        }
        RideReport {
            own: own.measures(crate::motion::WARMUP_S),
            others: others
                .into_iter()
                .map(|(id, tr)| (id, tr.measures(crate::motion::WARMUP_S)))
                .collect(),
        }
    }

    /// Through the simulated network with `profile` both ways (seeded:
    /// the same seed, the same ride).
    pub fn through(&self, profile: &ocw_server::netsim::Profile, seed: u64) -> RideReport {
        use ocw_server::netsim::Link;
        let mut down = Link::new(profile.clone(), seed);
        let mut up = Link::new(profile.clone(), seed.wrapping_mul(31).wrapping_add(17));
        self.run(&mut down, &mut up, profile.latency_s)
    }

    /// On a perfect link with `latency_s` each way.
    pub fn ideal(&self, latency_s: f64) -> RideReport {
        self.run(
            &mut Ideal::new(latency_s),
            &mut Ideal::new(latency_s),
            latency_s,
        )
    }
}

fn print(label: &str, r: &RideReport) {
    let w = r.others_worst();
    eprintln!(
        "RIDE {label}: own step {:.3} m, accel p99 {:.3} max {:.3} (vs physics p99 {:.3}) m/s², jerk p99 {:.2} m/s³, lateral accel max {:.3}, heading excess {:.3}; corrections > 2 cm {:.1}/min, > 25 cm {:.1}/min, snaps {} | others: step {:.3} m ({} > 0.1 m), accel p99 {:.3} max {:.3} (vs physics p99 {:.3}), jerk p99 {:.2}, stops {:.2} s (longest {:.2}), lateral accel max {:.3} jerk p99 {:.2} step {:.3}, heading excess {:.3} accel p99 {:.2}",
        r.own.step_max_m,
        r.own.accel_p99,
        r.own.accel_max,
        r.own.accel_vs_truth_p99,
        r.own.jerk_p99,
        r.own.lateral_accel_max,
        r.own.heading_excess_max,
        r.own.corrections_per_min,
        r.own.large_corrections_per_min,
        r.own.snaps,
        w.step_max_m,
        w.steps_over_lan,
        w.accel_p99,
        w.accel_max,
        w.accel_vs_truth_p99,
        w.jerk_p99,
        w.stopped_s,
        w.longest_stop_s,
        w.lateral_accel_max,
        w.lateral_jerk_p99,
        w.lateral_step_max_m,
        w.heading_excess_max,
        w.heading_accel_p99,
    );
}

/// The clocks every ride is checked at.
fn clocks() -> [Clock; 5] {
    [
        Clock::Fixed(60.0),
        Clock::Fixed(30.0),
        Clock::Fixed(25.0),
        Clock::Jittery(0x0c3a_11e7),
        Clock::Stalls(60.0),
    ]
}

/// Today's numbers for the record (`cargo test -p ocw-client
/// ride_smoothness_numbers -- --ignored --nocapture`); also written to
/// `test-output/perf/ride-smoothness.json`.
#[test]
#[ignore = "prints the numbers; run by hand"]
fn ride_smoothness_numbers() {
    let mut rows = Vec::new();
    for free in [false, true] {
        for clock in clocks() {
            let ride = NetRide {
                free,
                clock,
                ..Default::default()
            };
            let label = format!(
                "{} {}",
                if free { "free ride" } else { "route" },
                clock.name()
            );
            let r = ride.ideal(0.0);
            print(&label, &r);
            rows.push(serde_json::json!({
                "ride": label,
                "own": r.own,
                "others_worst": r.others_worst(),
            }));
        }
    }
    use ocw_server::netsim::Profile;
    for profile in [
        Profile::lan(),
        Profile::home_wifi(),
        Profile::mobile_4g(),
        Profile::transatlantic(),
        Profile::bad(),
        Profile::reference(),
        Profile::reordering(),
        Profile::outage(30.0, 1.0),
        Profile::outage(30.0, 3.0),
    ] {
        for clock in [Clock::Fixed(60.0), Clock::Fixed(25.0)] {
            let ride = NetRide {
                clock,
                // 4G's outage comes every 2 minutes.
                seconds: if profile.name == "mobile-4g" {
                    150.0
                } else {
                    60.0
                },
                ..Default::default()
            };
            let label = format!("route {} {}", profile.name, clock.name());
            let r = ride.through(&profile, 7);
            print(&label, &r);
            rows.push(serde_json::json!({
                "ride": label,
                "own": r.own,
                "others_worst": r.others_worst(),
            }));
        }
    }
    let r = NetRide {
        clock: Clock::Fixed(25.0),
        v540_bug: true,
        ..Default::default()
    }
    .ideal(0.0);
    print("route 25 fps with v5.40's bug", &r);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-output/perf");
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = std::fs::write(
            dir.join("ride-smoothness.json"),
            serde_json::to_string_pretty(&rows).unwrap_or_default(),
        );
    }
}

/// Floors of [`crate::motion::ride::frame_rate_differences`]: values
/// below the thresholds' scale count as equal (acceleration, jerk, step).
const FLOORS: (f64, f64, f64) = (
    crate::motion::ride::ACCEL_VS_PHYSICS_P99,
    // Twice the jerk threshold: jerk at p99 is the most frame-rate
    // dependent measure (1.5 m/s³ at 25 fps, 2.5 at 60 on the same ride).
    2.0 * crate::motion::ride::JERK_P99,
    crate::motion::ride::MAX_STEP_LAN_M,
);

/// Own-rider corrections above 2 cm in at most 1 % of the snapshots (10
/// a second: 6 a minute).
const LAN_CORRECTIONS_PER_MIN: f64 = 6.0;

/// The own rider on the local server or a LAN, on a route and in free
/// ride through the grid's junctions, at 60, 30, 25 fps and a jittery
/// clock: every ride row of 11.4.2 holds (no step, acceleration with the
/// physics, jerk, sideways, heading against v · κ, no correction > 25 cm,
/// > 2 cm in under 1 % of the snapshots).
#[test]
fn the_own_rider_is_smooth_on_a_lan_at_any_frame_rate() {
    for free in [false, true] {
        for clock in &clocks()[..4] {
            let r = NetRide {
                free,
                clock: *clock,
                ..Default::default()
            }
            .through(&ocw_server::netsim::Profile::lan(), 1);
            let broken = RideLimits::LAN.check(&r.own);
            assert!(
                broken.is_empty(),
                "free {free}, {}: {broken:?}\n{:?}",
                clock.name(),
                r.own
            );
            assert!(
                r.own.corrections_per_min <= LAN_CORRECTIONS_PER_MIN,
                "{:?}",
                r.own
            );
            assert!(r.own.frames > 1000);
        }
    }
}

/// The other riders on a LAN: no step beyond their own movement (≤ 0.1 m
/// in a frame), never standing, the heading with the road – at every
/// clock, on a route and through junctions.
#[test]
fn the_others_move_without_steps_on_a_lan() {
    for free in [false, true] {
        for clock in &clocks()[..4] {
            let r = NetRide {
                free,
                clock: *clock,
                ..Default::default()
            }
            .through(&ocw_server::netsim::Profile::lan(), 2);
            assert_eq!(r.others.len(), 4, "the bots are drawn");
            for (id, m) in &r.others {
                let ok = m.step_max_m <= crate::motion::ride::MAX_STEP_LAN_M
                    && m.stopped_s == 0.0
                    && m.heading_excess_max <= crate::motion::ride::HEADING_RATE_MARGIN
                    && m.heading_accel_p99 <= crate::motion::ride::HEADING_ACCEL;
                assert!(ok, "free {free}, {}, rider {}: {m:?}", clock.name(), id.0);
            }
        }
    }
}

/// Frame-rate independence (v5.40's bug was a 25 fps-only effect): the
/// own rider measures the same at 25, 30, 60 fps and on a jittery clock,
/// the others the same at the fixed rates (within 20 %, on the scale of
/// the thresholds).
#[test]
fn the_same_ride_measures_the_same_at_any_frame_rate() {
    for free in [false, true] {
        let ride = |clock| {
            NetRide {
                free,
                clock,
                ..Default::default()
            }
            .ideal(0.0)
        };
        let base = ride(Clock::Fixed(60.0));
        for clock in [
            Clock::Fixed(30.0),
            Clock::Fixed(25.0),
            Clock::Jittery(0x0c3a_11e7),
        ] {
            let r = ride(clock);
            let d = crate::motion::ride::frame_rate_differences(&base.own, &r.own, FLOORS);
            assert!(d.is_empty(), "own, free {free}, {}: {d:?}", clock.name());
            if matches!(clock, Clock::Fixed(_)) {
                let d = crate::motion::ride::frame_rate_differences(
                    &base.others_worst(),
                    &r.others_worst(),
                    // The others' acceleration and jerk are dominated by
                    // the cm rounding of the snapshots (see
                    // `the_others_drawn_speed_follows_the_physics_on_a_lan`).
                    (2.0, 50.0, crate::motion::ride::MAX_STEP_LAN_M),
                );
                assert!(d.is_empty(), "others, free {free}, {}: {d:?}", clock.name());
            }
        }
    }
}

/// The regression check of 11.4.2 S3: v5.40's bug (snapshots read late
/// at 25 fps taken as fresh) reintroduced fails the own-rider rules – 600
/// corrections a minute, the drawn acceleration 1.6 m/s² off the
/// physics – while today's client passes them on the same ride. The
/// reconcile by the snapshot's age (an older server; with the input ack
/// of 6.2.1 O2 the late read no longer matters at all, checked too).
#[test]
fn the_v540_bug_fails_the_ride_checks_when_reintroduced() {
    let ride = |bug, by_age| {
        NetRide {
            clock: Clock::Fixed(25.0),
            v540_bug: bug,
            by_age,
            ..Default::default()
        }
        .ideal(0.0)
    };
    let acked = ride(true, false);
    assert!(
        acked.own.corrections_per_min <= LAN_CORRECTIONS_PER_MIN,
        "with the input ack the late read changes nothing: {:?}",
        acked.own
    );
    let ride = |bug| ride(bug, true);
    let fixed = ride(false);
    let own_broken: Vec<_> = fixed
        .broken(RideLimits::LAN, RideLimits::MOBILE)
        .into_iter()
        .filter(|b| b.starts_with("own"))
        .collect();
    assert!(own_broken.is_empty(), "{own_broken:?}");
    assert!(fixed.own.corrections_per_min <= LAN_CORRECTIONS_PER_MIN);
    let buggy = ride(true);
    let broken = RideLimits::LAN.check(&buggy.own);
    assert!(
        broken.iter().any(|b| b.starts_with("accel vs physics")),
        "{broken:?} {:?}",
        buggy.own
    );
    assert!(buggy.own.corrections_per_min > 100.0, "{:?}", buggy.own);
}

/// Under every network profile of 11.4.2 Q5 and 6.2.1 the own rider
/// never snaps and never steps (the prediction carries it), and large
/// corrections stay within the profile's rule.
#[test]
fn the_own_rider_never_snaps_under_any_profile() {
    use ocw_server::netsim::Profile;
    for (profile, large_per_min) in [
        (Profile::lan(), 0.0),
        (Profile::home_wifi(), 1.0),
        (Profile::transatlantic(), 3.0),
        (Profile::reference(), 3.0),
        (Profile::reordering(), 1.0),
        (Profile::outage(30.0, 1.0), 1.0),
        (Profile::outage(30.0, 3.0), 3.0),
        (Profile::bad(), 3.0),
    ] {
        for clock in [Clock::Fixed(60.0), Clock::Fixed(25.0)] {
            let r = NetRide {
                clock,
                ..Default::default()
            }
            .through(&profile, 3);
            let m = &r.own;
            assert!(
                m.snaps == 0
                    && m.step_max_m <= crate::motion::ride::MAX_STEP_LAN_M
                    && m.large_corrections_per_min <= large_per_min,
                "{} {}: {m:?}",
                profile.name,
                clock.name()
            );
        }
    }
}

/// Today's numbers under impairment and on a stalling clock (2026-11-30,
/// before 6.2.1 N2 – N5): the rows the client does not meet yet are kept
/// as a ceiling so that nothing gets worse while the netcode is fixed –
/// (profile, fps, the others' largest step in a frame (m), their longest
/// stop (s), own corrections > 2 cm a minute). Lower the ceilings as the
/// fixes land.
#[test]
fn rides_under_impairment_are_no_worse_than_the_baseline() {
    use ocw_server::netsim::Profile;
    let rows: [(Profile, f64, f64, f64, f64); 16] = [
        (Profile::home_wifi(), 60.0, 0.045, 0.0, 0.0),
        (Profile::home_wifi(), 25.0, 0.075, 0.0, 40.3),
        (Profile::transatlantic(), 60.0, 0.636, 0.0, 0.0),
        (Profile::transatlantic(), 25.0, 0.637, 0.0, 0.0),
        (Profile::bad(), 60.0, 1.636, 0.10, 68.7),
        (Profile::bad(), 25.0, 1.547, 0.08, 162.4),
        (Profile::reference(), 60.0, 1.636, 0.10, 113.5),
        (Profile::reference(), 25.0, 1.547, 0.08, 146.1),
        (Profile::reordering(), 60.0, 0.632, 0.0, 0.0),
        (Profile::reordering(), 25.0, 0.632, 0.0, 0.0),
        (Profile::outage(30.0, 1.0), 60.0, 6.967, 0.87, 0.0),
        (Profile::outage(30.0, 1.0), 25.0, 6.967, 0.84, 0.0),
        (Profile::outage(30.0, 3.0), 60.0, 21.389, 2.87, 0.0),
        (Profile::outage(30.0, 3.0), 25.0, 21.389, 2.84, 0.0),
        (Profile::mobile_4g(), 60.0, 8.914, 0.90, 0.0),
        (Profile::mobile_4g(), 25.0, 8.909, 0.88, 122.1),
    ];
    let ceiling = |x: f64, slack: f64| x * 1.25 + slack;
    for (profile, hz, step, stop, corrections) in rows {
        let r = NetRide {
            clock: Clock::Fixed(hz),
            seconds: if profile.name == "mobile-4g" {
                150.0
            } else {
                60.0
            },
            ..Default::default()
        }
        .through(&profile, 7);
        let w = r.others_worst();
        assert!(
            w.step_max_m <= ceiling(step, 0.05)
                && w.longest_stop_s <= ceiling(stop, 0.05)
                && r.own.corrections_per_min <= ceiling(corrections, 3.0),
            "{} {hz} fps worse than the baseline ({step} m, {stop} s, {corrections}/min): others {w:?}, own {:?}",
            profile.name,
            r.own
        );
    }
    // The stalling clock (a 150 ms frame every 10 s) on a perfect link.
    let r = NetRide {
        clock: Clock::Stalls(60.0),
        ..Default::default()
    }
    .ideal(0.0);
    assert!(
        r.own.large_corrections_per_min <= ceiling(42.5, 3.0)
            && r.own.step_max_m <= ceiling(0.194, 0.05)
            && r.others_worst().step_max_m <= ceiling(1.149, 0.05),
        "{r:?}"
    );
}

/// The goal for the others under impairment (6.2.1 *Pass / fail*): before
/// 6.2.1 N1 – N5 they were placed by arrival time and stopped when no
/// snapshot was newer than the render time – a lost, late or reordered
/// snapshot or an outage showed as a step and a stop. Met since N1 – N5
/// (v7.85).
#[test]
fn the_others_meet_the_6_2_1_rules_under_impairment() {
    use ocw_server::netsim::Profile;
    for (profile, step) in [
        (Profile::home_wifi(), crate::motion::ride::MAX_STEP_LAN_M),
        (
            Profile::reference(),
            crate::motion::ride::MAX_CATCH_UP_STEP_M,
        ),
        (
            Profile::reordering(),
            crate::motion::ride::MAX_CATCH_UP_STEP_M,
        ),
        (
            Profile::outage(30.0, 1.0),
            crate::motion::ride::MAX_CATCH_UP_STEP_M,
        ),
    ] {
        let r = NetRide::default().through(&profile, 7);
        let w = r.others_worst();
        assert!(
            w.step_max_m <= step && w.stopped_s == 0.0,
            "{}: {w:?}",
            profile.name
        );
    }
}

/// The others' drawn speed on a LAN: within 0.3 m/s² of the physics at
/// p99, jerk p99 ≤ 5 m/s³, sideways ≤ 0.5 m/s². A snapshot carries the
/// distance and the lateral offset in whole centimetres; interpolated
/// linearly between them the drawn speed changed by up to 0.1 m/s at each
/// snapshot (p99 1.0 m/s², jerk 19 m/s³ until v8.12); since 6.2.1 R3's
/// interpolation with the sent speeds (v8.12) it follows the physics.
#[test]
fn the_others_drawn_speed_follows_the_physics_on_a_lan() {
    let r = NetRide::default().ideal(0.0);
    let w = r.others_worst();
    eprintln!(
        "R3 others on a LAN: accel vs physics p99 {:.3} m/s², jerk p99 {:.2} m/s³, lateral accel max {:.3} m/s²",
        w.accel_vs_truth_p99, w.jerk_p99, w.lateral_accel_max
    );
    let broken: Vec<_> = r
        .broken(RideLimits::LAN, RideLimits::LAN)
        .into_iter()
        .filter(|b| !b.starts_with("own"))
        .collect();
    assert!(broken.is_empty(), "{broken:?}");
}

/// A stalling frame clock (a 150 ms frame every 10 s) and a jittery one
/// do not pull the own rider. Until v8.12 the stall read up to 7 ticks of
/// snapshots late at once (42 corrections > 25 cm a minute); since 6.2.1
/// N9 / N10 the own rider is replayed from the input ack and drawn with
/// its visual offset.
#[test]
fn stalled_and_jittery_frames_do_not_pull_the_own_rider() {
    for clock in [Clock::Stalls(60.0), Clock::Jittery(0x0c3a_11e7)] {
        let r = NetRide {
            clock,
            ..Default::default()
        }
        .ideal(0.0);
        let broken: Vec<_> = r
            .broken(RideLimits::LAN, RideLimits::LAN)
            .into_iter()
            .filter(|b| b.starts_with("own"))
            .collect();
        assert!(broken.is_empty(), "{}: {broken:?}", clock.name());
    }
}

/// The goal for the others on a stalling and a jittery frame clock: not
/// moved by the frames. The others' rows only (the own rider's run above).
#[test]
#[ignore = "known failing after 6.2.1 N1 – N11 (v8.12): around a 150 ms frame stall the others' drawn acceleration peaks at 6.8 m/s² (max; p99 0.36 m/s², jerk p99 7.4 m/s³) – the playback after a stall (6.2.1 R2), not the protocol"]
fn stalled_and_jittery_frames_do_not_move_the_others() {
    for clock in [Clock::Stalls(60.0), Clock::Jittery(0x0c3a_11e7)] {
        let r = NetRide {
            clock,
            ..Default::default()
        }
        .ideal(0.0);
        let broken: Vec<_> = r
            .broken(RideLimits::LAN, RideLimits::LAN)
            .into_iter()
            .filter(|b| !b.starts_with("own"))
            .collect();
        assert!(broken.is_empty(), "{}: {broken:?}", clock.name());
    }
}

/// The riding line (5.2.1) as the server rides it, without the network:
/// bots in free ride through the grid's junctions hold their line with
/// little sideways acceleration (≤ 1.5 m/s² through the junction blends),
/// no sideways step in a tick and no surge.
#[test]
fn bots_hold_the_riding_line_smoothly_through_junctions() {
    let mut h = Harness::free(4);
    h.ride(240.0, 2.0);
    let mut tracks: BTreeMap<RiderId, RideTrack> = BTreeMap::new();
    let bots = h.server.session().bots();
    assert_eq!(bots.len(), 4);
    let mut t = h.time_s;
    for _ in 0..(90 * ocw_core::SIM_TICK_HZ) {
        let _ = h.server.tick();
        t += ocw_core::SIM_DT;
        for id in &bots {
            if let Some(s) = h.server.session().rider_state(*id) {
                tracks.entry(*id).or_default().push(RideSample {
                    at_s: t,
                    distance: s.distance,
                    lateral: s.lateral_offset,
                    ..Default::default()
                });
            }
        }
    }
    for (id, tr) in &tracks {
        let m = tr.measures(crate::motion::WARMUP_S);
        eprintln!("LINE bot {}: {m:?}", id.0);
        let broken = RideLimits::LAN.line_change().check(&m);
        assert!(broken.is_empty(), "bot {}: {broken:?} {m:?}", id.0);
    }
}
