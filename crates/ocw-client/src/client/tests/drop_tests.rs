//! After a network drop (spec 6.2.1 *After a drop*): the own rider and
//! the others as the rider sees them, `ClientCore` against the in-memory
//! `GameServer` with both directions cut for 1 – 25 s, in a group of 20
//! and alone.
//!
//! `cargo test -p ocw-client drop_numbers -- --ignored --nocapture`
//! prints the table of 6.2.1 *After a drop*.

use ocw_server::netsim::{Channel, Link, Profile};

use super::*;

/// The own power (W).
const WATTS: f64 = 220.0;
/// One-way latency (s).
const LATENCY_S: f64 = 0.02;

/// A ride with one drop.
#[derive(Debug, Clone, Copy)]
struct NetDrop {
    /// Other riders (server bots; 19: a group of 20).
    others: u32,
    /// Collisions and autodrive's avoidance, as `ocw-server` has them.
    collisions: bool,
    /// Free ride on the road grid (through junctions), else the hilly loop.
    free: bool,
    /// The drop starts this long after the start (s) and lasts so long.
    at_s: f64,
    len_s: f64,
    /// The own power from the middle of the drop on.
    watts_after: f64,
    /// An older server's snapshots: no input ack (by the age).
    old_server: bool,
    /// What waited in QUIC's buffers comes first (after a drop that filled
    /// the congestion window, 6.2 *After a drop*): the samples oldest
    /// first, and a snapshot 0.7 s old.
    queued: bool,
}

impl Default for NetDrop {
    fn default() -> Self {
        Self {
            others: 19,
            collisions: true,
            free: false,
            at_s: 30.0,
            len_s: 5.0,
            watts_after: WATTS,
            old_server: false,
            queued: false,
        }
    }
}

/// What was seen from the drop's start to 10 s after its end.
#[derive(Debug, Clone, Copy, Default)]
struct Seen {
    /// The largest move of the own prediction by one snapshot (m).
    own_correction_m: f64,
    /// The largest drawn step of the own rider in a frame beyond its
    /// speed (m), and the smallest drawn step (m; negative: backwards).
    own_jump_m: f64,
    own_least_step_m: f64,
    /// The same for the others (the worst rider).
    others_jump_m: f64,
    others_least_step_m: f64,
    /// Frames in which the own rider was drawn inside another one.
    overlap_frames: u32,
    /// Until the own visual offset was under 0.25 m for good (s after the
    /// drop's end).
    own_settled_s: f64,
    /// The own rider's drawn speed at its lowest and highest against the
    /// server's (share of it).
    own_slowest: f64,
    own_fastest: f64,
    snaps_own: u64,
    snaps_others: u64,
    retaken: u64,
}

impl Seen {
    fn worst(self, o: Self) -> Self {
        Self {
            own_correction_m: self.own_correction_m.max(o.own_correction_m),
            own_jump_m: self.own_jump_m.max(o.own_jump_m),
            own_least_step_m: self.own_least_step_m.min(o.own_least_step_m),
            others_jump_m: self.others_jump_m.max(o.others_jump_m),
            others_least_step_m: self.others_least_step_m.min(o.others_least_step_m),
            overlap_frames: self.overlap_frames.max(o.overlap_frames),
            own_settled_s: self.own_settled_s.max(o.own_settled_s),
            own_slowest: self.own_slowest.min(o.own_slowest),
            own_fastest: self.own_fastest.max(o.own_fastest),
            snaps_own: self.snaps_own + o.snaps_own,
            snaps_others: self.snaps_others + o.snaps_others,
            retaken: self.retaken + o.retaken,
        }
    }

    fn row(&self) -> String {
        format!(
            "own corr {:6.2} m  jump {:6.2} m  least step {:6.3} m  settled {:5.2} s  speed {:3.0}-{:3.0} %  snaps {} retaken {} | others jump {:6.2} m  least step {:7.3} m  snaps {} | overlap {} frames",
            self.own_correction_m,
            self.own_jump_m,
            self.own_least_step_m,
            self.own_settled_s,
            self.own_slowest * 100.0,
            self.own_fastest * 100.0,
            self.snaps_own,
            self.retaken,
            self.others_jump_m,
            self.others_least_step_m,
            self.snaps_others,
            self.overlap_frames,
        )
    }
}

fn channel(datagram: bool) -> Channel {
    if datagram {
        Channel::Datagram
    } else {
        Channel::Stream
    }
}

impl NetDrop {
    fn run(&self) -> Seen {
        let config = ServerConfig {
            bots: self.others,
            start_m: 0.0,
            allow_dev_commands: true,
            collisions: self.collisions,
            ..Default::default()
        };
        let (name, profile) = ("Ada Rider", RiderProfile::default());
        let (server, client) = if self.free {
            let net = Arc::new(RoadNetwork::new(grid()));
            let edge = (0..net.graph().edges.len())
                .find(|&e| net.edge(e).from.0 == 1 && net.edge(e).to.0 == 2)
                .unwrap();
            let start = ocw_sim::FreeRideStart {
                edge,
                offset_m: 50.0,
                forward: true,
            };
            let course = ocw_server::Course::FreeRide {
                net: net.clone(),
                start,
            };
            (
                GameServer::new(course, config),
                ClientCore::free_ride(net, name, profile),
            )
        } else {
            (
                GameServer::new(Route::test_hills(), config),
                ClientCore::new(Route::test_hills(), name, profile),
            )
        };
        let mut h = Harness::with(server, client);
        // A bunch: everyone at about the own power, each with the bots'
        // slow variation of 10 %.
        for (i, id) in h.server.session().bots().into_iter().enumerate() {
            h.server
                .session_mut_for_tests()
                .set_bot_power(id, WATTS - 9.0 + i as f64, false);
        }
        h.ride(WATTS, self.at_s - 2.0);
        if self.old_server {
            h.client.sync.input_ack = false;
        }
        let (start, end) = (self.at_s, self.at_s + self.len_s);
        let profile = Profile {
            latency_s: LATENCY_S,
            ..Profile::outage(start, self.len_s)
        };
        let mut down = Link::new(profile.clone(), 3);
        let mut up = Link::new(profile, 4);
        let own = h.client.rider_id().expect("joined");
        let mut waiting: std::collections::VecDeque<Vec<u8>> = Default::default();
        let mut probed = false;
        let mut old_snapshot: Option<Vec<u8>> = None;
        let mut seen = Seen {
            own_slowest: 1.0,
            own_fastest: 1.0,
            own_least_step_m: f64::INFINITY,
            others_least_step_m: f64::INFINITY,
            ..Default::default()
        };
        let (stats0, sync0) = (h.client.stats().clone(), h.client.sync_stats());
        let dt = 1.0 / 60.0;
        let mut t = h.time_s;
        let mut server_clock = t + 0.007;
        let mut acc = 0.0;
        let mut last_sample = t;
        let mut prev: BTreeMap<RiderId, f64> = BTreeMap::new();
        let steps = ((end + 10.0 - t) / dt) as usize;
        for _ in 0..steps {
            t += dt;
            h.time_s = t;
            while server_clock <= t {
                let at = server_clock;
                for (_, m) in up.receive(at) {
                    for r in h.server.handle(h.conn, &m) {
                        down.send(at, Channel::Stream, r);
                    }
                }
                let out = h.server.tick();
                let mine: Vec<Vec<u8>> = h
                    .server
                    .take_directed()
                    .into_iter()
                    .filter(|(c, _)| *c == h.conn)
                    .map(|(_, m)| m)
                    .collect();
                for m in out.into_iter().chain(mine) {
                    let ch = channel(ocw_server::wire::server_unreliable(&m));
                    if self.queued && ch == Channel::Datagram && at < end - 0.7 {
                        old_snapshot = Some(m.clone());
                    }
                    down.send(at, ch, m);
                }
                if at >= end
                    && let Some(m) = old_snapshot.take()
                {
                    down.send(at, Channel::Datagram, m);
                }
                server_clock += ocw_core::SIM_DT;
            }
            let watched = t >= start;
            for (_, m) in down.receive(t) {
                let before = h.client.predictor.state().distance;
                h.receive(&m);
                if watched {
                    let moved = (h.client.predictor.state().distance - before).abs();
                    seen.own_correction_m = seen.own_correction_m.max(moved);
                    if moved > 0.1 && std::env::var("OCW_DROP_TRACE").is_ok() {
                        let me = h.client.predictor.state();
                        let there = h.server.session().rider_state(own).expect("rides");
                        eprintln!(
                            "  {:+.2} s moved {moved:.2} m, offset {:.2}, ack {:?}, lateral {:.2} / {:.2}, speed {:.2} / {:.2}, pass {:?}",
                            t - end,
                            h.client.own_offset(t).0,
                            h.client.sync.ack_offset,
                            me.lateral_offset,
                            there.lateral_offset,
                            me.speed,
                            there.speed,
                            h.client.avoid.pass_m,
                        );
                    }
                }
            }
            let mut sent = Vec::new();
            if t - last_sample >= 0.25 {
                last_sample = t;
                let w = if t > start + self.len_s * 0.5 {
                    self.watts_after
                } else {
                    WATTS
                };
                sent.extend(h.client.on_device_event(power(w, t)));
            }
            acc += dt;
            while acc >= ocw_core::SIM_DT - 1e-9 {
                h.client.predict_step();
                acc -= ocw_core::SIM_DT;
            }
            sent.extend(h.client.heartbeat());
            // The queue goes first, the newest sample at its end.
            let queued = self.queued && t >= start && (t < end + 0.1 || !waiting.is_empty());
            for m in sent {
                if queued {
                    // QUIC's datagram buffer: 8 KiB, the oldest dropped.
                    waiting.push_back(m);
                    while waiting.iter().map(Vec::len).sum::<usize>() > 8 * 1024 {
                        waiting.pop_front();
                    }
                } else {
                    let ch = channel(ocw_server::wire::client_unreliable(&m));
                    up.send(t, ch, m);
                }
            }
            if t >= end + 0.1 {
                // The first packet out is acknowledged a round trip later,
                // then the rest goes.
                let all = t >= end + 0.1 + 2.0 * LATENCY_S;
                let first = !std::mem::replace(&mut probed, true);
                let n = if all {
                    waiting.len()
                } else {
                    usize::from(first)
                };
                for w in waiting.drain(..n.min(waiting.len())) {
                    up.send(t, Channel::Datagram, w);
                }
            }
            let view = h.client.view(t, acc.max(0.0) / ocw_core::SIM_DT);
            let me = view[0].state;
            for v in &view {
                let d = v.state.distance;
                let Some(p) = prev.insert(v.id, d) else {
                    continue;
                };
                if !watched {
                    continue;
                }
                let truth = h.server.session().rider_state(v.id).expect("rides");
                let step = d - p;
                let jump = (step - truth.speed * dt).abs();
                if v.id == own {
                    // (A lap of the loop is no jump.)
                    seen.own_jump_m = seen.own_jump_m.max(jump);
                    seen.own_least_step_m = seen.own_least_step_m.min(step);
                    let share = step / (truth.speed * dt).max(1e-3);
                    seen.own_slowest = seen.own_slowest.min(share);
                    seen.own_fastest = seen.own_fastest.max(share);
                } else {
                    seen.others_jump_m = seen.others_jump_m.max(jump);
                    seen.others_least_step_m = seen.others_least_step_m.min(step);
                    let gap = (d - me.distance).abs();
                    let side = (v.state.lateral_offset - me.lateral_offset).abs();
                    seen.overlap_frames += u32::from(gap < 1.5 && side < 0.35);
                }
            }
            if t > end && h.client.own_offset(t).0.abs() > 0.25 {
                seen.own_settled_s = t - end;
            }
        }
        if self.others == 0 {
            seen.others_least_step_m = 0.0;
        }
        seen.snaps_own = h.client.sync_stats().own_snapped - sync0.own_snapped;
        seen.retaken = h.client.sync_stats().retaken - sync0.retaken;
        seen.snaps_others = h.client.stats().snapped - stats0.snapped;
        seen
    }

    /// The worst of the same ride with drops at four moments.
    fn worst(self) -> Seen {
        [30.0, 47.3, 61.1, 83.7]
            .into_iter()
            .map(|at_s| Self { at_s, ..self }.run())
            .reduce(Seen::worst)
            .unwrap()
    }
}

/// What must hold after every drop: nobody is put anywhere, the own rider
/// never moves backwards and never steps in a frame by more than the
/// correction's share of its speed.
fn smooth(s: &Seen, what: &str) {
    assert_eq!((s.snaps_own, s.retaken), (0, 0), "{what}: {}", s.row());
    assert!(s.own_jump_m < 0.08, "{what}: {}", s.row());
    assert!(s.own_least_step_m > 0.0, "{what}: {}", s.row());
}

/// The bug as the rider saw it: in a group of 20 the client let the others
/// roll to a stop, autodrive braked behind them, and when the server was
/// heard again the own rider was put 39 m (5 s), 90 m (10 s) or 262 m
/// (25 s) forward, the others 45 – 323 m.
#[test]
fn in_a_group_the_own_rider_rides_on_through_a_drop() {
    for (len_s, own_m, others_m) in [
        (1.0, 0.25, 0.1),
        (5.0, 0.5, 0.1),
        (10.0, 1.5, 0.15),
        (25.0, 10.0, 0.5),
    ] {
        let s = NetDrop {
            len_s,
            ..Default::default()
        }
        .worst();
        let what = format!("{len_s} s in a group");
        smooth(&s, &what);
        assert!(s.own_correction_m < own_m, "{what}: {}", s.row());
        assert_eq!(s.snaps_others, 0, "{what}: {}", s.row());
        assert!(s.others_jump_m < others_m, "{what}: {}", s.row());
        // Nobody is ridden into while the server is silent or after it.
        if len_s < 20.0 {
            assert!(s.others_least_step_m > 0.0, "{what}: {}", s.row());
            assert_eq!(s.overlap_frames, 0, "{what}: {}", s.row());
        }
    }
}

/// Alone on the road the prediction and the server agree through any drop
/// (so what a group added came from the others).
#[test]
fn alone_the_own_rider_rides_on_through_a_drop() {
    for len_s in [1.0, 5.0, 10.0, 25.0] {
        let s = NetDrop {
            others: 0,
            len_s,
            ..Default::default()
        }
        .run();
        smooth(&s, &format!("{len_s} s alone"));
        assert!(s.own_correction_m < 0.05, "{len_s} s: {}", s.row());
    }
}

/// What waited in QUIC's buffers comes first after a longer drop: inputs
/// seconds old and an old snapshot move nobody.
#[test]
fn old_packets_after_a_drop_move_nobody() {
    for (others, own_m) in [(19, 1.0), (0, 0.3)] {
        let s = NetDrop {
            others,
            queued: true,
            ..Default::default()
        }
        .worst();
        let what = format!("queued data, {others} others");
        smooth(&s, &what);
        assert!(s.own_correction_m < own_m, "{what}: {}", s.row());
        assert_eq!(s.snaps_others, 0, "{what}: {}", s.row());
    }
}

/// An older server (no input ack): the same, by the snapshot's age.
#[test]
fn on_an_older_server_a_drop_is_ridden_through_too() {
    let s = NetDrop {
        old_server: true,
        ..Default::default()
    }
    .worst();
    smooth(&s, "older server");
    assert!(s.own_correction_m < 0.5, "{}", s.row());
}

/// The rider pedals harder, or stops pedalling, during the drop: the
/// server cannot know and rode on at the old power. Its word counts, the
/// difference is blended.
#[test]
fn a_power_change_in_a_drop_is_blended() {
    for (others, watts_after) in [(19, 320.0), (0, 0.0)] {
        for len_s in [5.0, 25.0] {
            let s = NetDrop {
                others,
                watts_after,
                len_s,
                ..Default::default()
            }
            .worst();
            let what = format!("{len_s} s, {others} others, then {watts_after} W");
            smooth(&s, &what);
            assert!(s.own_correction_m > 0.1, "{what}: {}", s.row());
            if len_s < 6.0 {
                assert!(s.own_correction_m < 2.0, "{what}: {}", s.row());
            }
        }
    }
}

/// Free ride: the others' paths go on beyond the last junction the server
/// had locked for them. (Before: the others 36 m on at once after 5 s, the
/// own rider 16 m back after 10 s.) After 10 s the riders have passed
/// junctions whose exits the client can only guess: the correction is
/// metres, but ridden off.
#[test]
fn in_a_free_ride_a_drop_is_ridden_through() {
    for (len_s, own_m) in [(5.0, 1.0), (10.0, 15.0)] {
        let s = NetDrop {
            free: true,
            len_s,
            ..Default::default()
        }
        .worst();
        let what = format!("{len_s} s in a free ride");
        assert_eq!((s.snaps_own, s.snaps_others), (0, 0), "{what}: {}", s.row());
        assert!(s.own_jump_m < 0.15, "{what}: {}", s.row());
        assert!(s.own_least_step_m > 0.0, "{what}: {}", s.row());
        assert!(s.own_correction_m < own_m, "{what}: {}", s.row());
        assert!(s.others_jump_m < 0.25, "{what}: {}", s.row());
    }
}

/// The table of 6.2.1 *After a drop* (`--ignored --nocapture`).
#[test]
#[ignore]
fn drop_numbers() {
    for (name, base) in [
        ("group", NetDrop::default()),
        (
            "alone",
            NetDrop {
                others: 0,
                ..Default::default()
            },
        ),
        (
            "group, free ride",
            NetDrop {
                free: true,
                ..Default::default()
            },
        ),
        (
            "group, no collisions",
            NetDrop {
                collisions: false,
                ..Default::default()
            },
        ),
        (
            "group, old server",
            NetDrop {
                old_server: true,
                ..Default::default()
            },
        ),
        (
            "group, queued data",
            NetDrop {
                queued: true,
                ..Default::default()
            },
        ),
        (
            "alone, queued data",
            NetDrop {
                others: 0,
                queued: true,
                ..Default::default()
            },
        ),
        (
            "group, 220 -> 320 W",
            NetDrop {
                watts_after: 320.0,
                ..Default::default()
            },
        ),
        (
            "alone, 220 -> 0 W",
            NetDrop {
                others: 0,
                watts_after: 0.0,
                ..Default::default()
            },
        ),
    ] {
        if std::env::var("OCW_DROP_ONLY").is_ok_and(|n| n != name) {
            continue;
        }
        for len_s in [1.0, 5.0, 10.0, 25.0] {
            let s = NetDrop { len_s, ..base }.worst();
            eprintln!("DROP {name:<22} {len_s:>4.0} s: {}", s.row());
        }
    }
}
