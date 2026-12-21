//! The protocol half of spec 6.2.1 (N6 – N11) at the layer the rider
//! sees it: a `ClientCore` against the in-memory `GameServer`, the
//! messages through the simulated network where a row needs one
//! (`ocw_server::netsim`), and an *older server* emulated by a filter that
//! strips what a 0.2.9 server does not know (it ignores the new fields;
//! it never sends compact snapshots, `RiderInfo` or the input ack).
//!
//! Rows: compatibility both ways (old client ↔ new server, new client ↔
//! old server); the uplink loss (no input lost); the sprint replayed from
//! the input ack (own corrections ≤ 5 cm under jitter); the own rider
//! drawn without a step (O4); a lost part of a split snapshot; the late
//! junction rows (the copy in the samples, the server's grace, a forced
//! mismatch blended); a restarted rider kept in place until its new path
//! comes (P4).

use ocw_server::netsim::{Channel, Link, Profile};

use super::*;

/// What an older server (0.2.9) makes of a client message: the fields it
/// does not know are gone.
fn as_old_server_reads(bytes: &[u8]) -> Vec<u8> {
    let Ok(mut m) = ocw_protocol::decode_client(bytes) else {
        return bytes.to_vec();
    };
    match &mut m {
        C::Hello(h) => h.compact_snapshots = false,
        C::Sample(s) => {
            s.client_tick = 0;
            s.recent.clear();
            s.steer = None;
            s.turn = None;
        }
        C::Turn(t) => t.chosen_at_cm = 0,
        _ => {}
    }
    encode(&client_message(m))
}

/// What an older server sends where the new one sends more.
fn as_old_server_sends(bytes: &[u8]) -> Vec<u8> {
    let Ok(mut m) = decode_server(bytes) else {
        return bytes.to_vec();
    };
    match &mut m {
        S::Welcome(w) => {
            w.compact_snapshots = false;
            w.input_ack = false;
        }
        S::Snapshot(s) => {
            for u in &mut s.riders {
                u.input_client_tick = 0;
                u.inputs_missed = 0;
            }
        }
        _ => {}
    }
    encode(&ocw_protocol::server_message(m))
}

/// A rig: one client, the server on its own 50 Hz clock, frames at 60 Hz,
/// the links optional (none: perfect), the server new or emulated old.
struct Rig {
    server: GameServer,
    conn: ocw_server::ConnectionId,
    client: ClientCore,
    old_server: bool,
    up: Option<Link>,
    down: Option<Link>,
    t: f64,
    server_clock: f64,
    acc: f64,
    last_sample: f64,
    /// Own corrections (|error| at each snapshot) after the warm-up.
    corrections: Vec<f64>,
    /// The drawn own rider's largest step in a frame beyond its speed.
    own_step_max: f64,
    prev_own: Option<f64>,
    /// Samples sent.
    samples: u64,
}

impl Rig {
    fn new(bots: u32, old_server: bool) -> Self {
        let mut server = GameServer::new(
            route(),
            ServerConfig {
                bots,
                start_m: 0.0,
                allow_dev_commands: true,
                ..Default::default()
            },
        );
        let conn = server.connect();
        let mut client = ClientCore::new(route(), "Ada Rider", RiderProfile::default());
        let mut hello = client.hello();
        if old_server {
            hello = as_old_server_reads(&hello);
        }
        let replies = server.handle(conn, &hello);
        for r in replies {
            let r = if old_server {
                as_old_server_sends(&r)
            } else {
                r
            };
            client.on_server_message(&r, 0.0);
        }
        Self {
            server,
            conn,
            client,
            old_server,
            up: None,
            down: None,
            t: 0.0,
            server_clock: 0.007,
            acc: 0.0,
            last_sample: -1.0,
            corrections: Vec::new(),
            own_step_max: 0.0,
            prev_own: None,
            samples: 0,
        }
    }

    fn send_up(&mut self, at: f64, m: Vec<u8>) {
        let m = if self.old_server {
            as_old_server_reads(&m)
        } else {
            m
        };
        let datagram = ocw_server::wire::client_unreliable(&m);
        match &mut self.up {
            Some(l) => l.send(
                at,
                if datagram {
                    Channel::Datagram
                } else {
                    Channel::Stream
                },
                m,
            ),
            None => {
                for r in self.server.handle(self.conn, &m) {
                    self.send_down(at, r);
                }
            }
        }
    }

    fn send_down(&mut self, at: f64, m: Vec<u8>) {
        let m = if self.old_server {
            as_old_server_sends(&m)
        } else {
            m
        };
        let datagram = ocw_server::wire::server_unreliable(&m);
        match &mut self.down {
            Some(l) => l.send(
                at,
                if datagram {
                    Channel::Datagram
                } else {
                    Channel::Stream
                },
                m,
            ),
            None => {
                self.client.on_server_message(&m, at);
            }
        }
    }

    /// Rides `seconds` at `watts(t)`; corrections are recorded after
    /// `warm_s` of the rig's time.
    fn ride(&mut self, seconds: f64, warm_s: f64, watts: impl Fn(f64) -> f64) {
        let dt = 1.0 / 60.0;
        for _ in 0..(seconds / dt).round() as usize {
            self.t += dt;
            let t = self.t;
            while self.server_clock <= t {
                let at = self.server_clock;
                if let Some(up) = &mut self.up {
                    for (_, m) in up.receive(at) {
                        for r in self.server.handle(self.conn, &m) {
                            self.send_down(at, r);
                        }
                    }
                }
                let out = self.server.tick();
                let conn = self.conn;
                let mine: Vec<Vec<u8>> = self
                    .server
                    .take_directed()
                    .into_iter()
                    .filter(|(c, _)| *c == conn)
                    .map(|(_, m)| m)
                    .collect();
                for m in out.into_iter().chain(mine) {
                    self.send_down(at, m);
                }
                self.server_clock += ocw_core::SIM_DT;
            }
            if let Some(down) = &mut self.down {
                let got = down.receive(t);
                for (_, m) in got {
                    let before = self.client.stats().snapshots;
                    self.client.on_server_message(&m, t);
                    if self.client.stats().snapshots > before && t > warm_s {
                        self.corrections.push(self.client.prediction_error().abs());
                    }
                }
            }
            if t - self.last_sample >= 0.25 {
                self.last_sample = t;
                if let Some(s) = self.client.on_device_event(power(watts(t), t)) {
                    self.samples += 1;
                    self.send_up(t, s);
                }
            }
            self.acc += dt;
            while self.acc >= ocw_core::SIM_DT - 1e-9 {
                self.client.predict_step();
                self.acc -= ocw_core::SIM_DT;
            }
            if let Some(s) = self.client.heartbeat() {
                self.samples += 1;
                self.send_up(t, s);
            }
            let view = self.client.view(t, self.acc.max(0.0) / ocw_core::SIM_DT);
            if let Some(own) = view.first().filter(|_| t > warm_s) {
                let d = own.state.distance;
                if let Some(p) = self.prev_own {
                    let step = (d - p - own.state.speed * dt).abs();
                    self.own_step_max = self.own_step_max.max(step);
                }
                self.prev_own = Some(d);
            }
        }
    }

    fn max_correction(&self) -> f64 {
        self.corrections.iter().copied().fold(0.0, f64::max)
    }
}

/// A new client on an older server (0.2.9): it joins, rides and sees the
/// others with their names and looks from the full snapshots, reconciles
/// by the snapshot's age (no input ack) and still draws the own rider
/// without a step (O4 needs nothing from the server).
#[test]
fn a_new_client_rides_on_an_older_server() {
    let mut r = Rig::new(3, true);
    r.down = Some(Link::new(Profile::home_wifi(), 7));
    r.up = Some(Link::new(Profile::home_wifi(), 8));
    r.ride(30.0, 10.0, |_| 250.0);
    assert!(!r.client.compact_snapshots() && !r.client.input_ack());
    let view = r.client.view(r.t, 0.0);
    assert_eq!(view.len(), 4, "the own rider and three bots");
    assert!(
        view[1..]
            .iter()
            .all(|v| !v.name.is_empty() && v.look.is_some())
    );
    let s = r.client.sync_stats();
    assert_eq!(s.replayed, 0, "{s:?}");
    assert!(s.by_age > 100, "{s:?}");
    assert_eq!(s.own_snapped, 0, "{s:?}");
    assert!(r.own_step_max < 0.05, "own step {:.3} m", r.own_step_max);
}

/// An older client (0.2.9: no `compact_snapshots`) and a new one in one
/// session on a new server: the old one gets the full snapshot with every
/// name and look, the new one the compact one with `RiderInfo`; each sees
/// the other by name.
#[test]
fn an_older_client_and_a_new_one_ride_together() {
    let mut server = GameServer::new(
        route(),
        ServerConfig {
            bots: 2,
            start_m: 0.0,
            ..Default::default()
        },
    );
    let old = server.connect();
    let old_hello = as_old_server_reads(
        &ClientCore::new(route(), "Bea Climber", RiderProfile::default()).hello(),
    );
    let mut old_client = ClientCore::new(route(), "Bea Climber", RiderProfile::default());
    for r in server.handle(old, &old_hello) {
        old_client.on_server_message(&r, 0.0);
    }
    let new = server.connect();
    let mut new_client = ClientCore::new(route(), "Ada Rider", RiderProfile::default());
    let mut infos = 0;
    for r in server.handle(new, &new_client.hello()) {
        infos += usize::from(matches!(decode_server(&r), Ok(S::RiderInfo(_))));
        new_client.on_server_message(&r, 0.0);
    }
    assert_eq!(infos, 4, "every rider's RiderInfo with the welcome");
    let (mut old_full, mut new_compact) = (0, 0);
    for k in 0..100 {
        let t = f64::from(k) * ocw_core::SIM_DT;
        let out = server.tick();
        assert!(
            out.iter()
                .all(|m| !matches!(decode_server(m), Ok(S::Snapshot(_)))),
            "with a compact client every snapshot goes to its connection"
        );
        for (c, m) in server.take_directed() {
            if let Ok(S::Snapshot(s)) = decode_server(&m) {
                let named = s.riders.iter().all(|u| !u.display_name.is_empty());
                if c == old {
                    assert!(named && s.riders.iter().all(|u| u.look.is_some()));
                    old_full += 1;
                } else {
                    assert!(s.riders.iter().all(|u| u.display_name.is_empty()));
                    new_compact += 1;
                }
            }
            if c == old {
                old_client.on_server_message(&m, t);
            } else {
                new_client.on_server_message(&m, t);
            }
        }
        old_client.predict_step();
        new_client.predict_step();
    }
    assert_eq!((old_full, new_compact), (20, 20));
    let names = |c: &ClientCore| -> Vec<String> {
        c.view(2.0, 0.0).iter().map(|v| v.name.clone()).collect()
    };
    assert!(names(&old_client).contains(&"Ada Rider".to_string()));
    assert!(names(&new_client).contains(&"Bea Climber".to_string()));
    assert!(!new_client.compact_snapshots() || new_client.sync_stats().rider_infos >= 4);
    assert!(!old_client.compact_snapshots());
}

/// Uplink loss 10 % in bursts of three (the pass / fail row): every input
/// reaches the server – the samples repeat the last four – and the own
/// rider has no correction > 0.25 m from it.
#[test]
fn uplink_loss_loses_no_input() {
    let mut r = Rig::new(2, false);
    r.up = Some(Link::new(
        Profile {
            name: "uplink-bursts",
            latency_s: 0.02,
            jitter_s: 0.005,
            loss: 0.0,
            // Bursts of 3 lose ~10 % of the samples.
            burst_enter: 0.035,
            burst_len: 3.0,
            ..Profile::lan()
        },
        3,
    ));
    r.down = Some(Link::new(Profile::lan(), 4));
    // Power changes now and then (a lost sample would show).
    r.ride(60.0, 10.0, |t| 200.0 + 50.0 * ((t / 7.0).floor() % 3.0));
    let lost = r.up.as_ref().unwrap().stats().lost;
    assert!(lost > 30, "the profile lost {lost} samples");
    let own = r.client.rider_id().unwrap();
    let log = r.server.input_log(own).expect("inputs");
    eprintln!(
        "UPLINK bursts: {lost} of {} samples lost on the way, {log:?}",
        r.samples
    );
    // Every sample repeats the last four: only a burst of five or more
    // (the Gilbert–Elliott bursts of mean 3 are geometric) costs inputs.
    assert!(
        log.missed * 100 <= log.applied,
        "{log:?}, {lost} lost on the way"
    );
    assert!(log.missed * 4 < lost, "{log:?}, {lost} lost on the way");
    assert!(log.applied + 5 >= r.samples, "{log:?} of {}", r.samples);
    assert!(r.max_correction() <= 0.25, "{:.3} m", r.max_correction());
}

/// A sprint (200 → 600 W) under jitter (the reference profile's 80 ± 40
/// ms, no loss): replayed from the input ack, the own corrections stay ≤ 5
/// cm (O2 / O3); an older server's age-based reconciliation, for
/// comparison, is printed.
#[test]
fn a_sprint_under_jitter_is_replayed_without_correction() {
    let ride = |old: bool| {
        let mut r = Rig::new(0, old);
        let jitter = Profile {
            loss: 0.0,
            ..Profile::reference()
        };
        r.down = Some(Link::new(jitter.clone(), 11));
        r.up = Some(Link::new(jitter, 12));
        r.ride(40.0, 10.0, |t| {
            if (t / 10.0).floor() % 2.0 == 1.0 {
                600.0
            } else {
                200.0
            }
        });
        r
    };
    let new = ride(false);
    let old = ride(true);
    eprintln!(
        "SPRINT own correction max: replayed {:.3} m ({} replayed), by age {:.3} m",
        new.max_correction(),
        new.client.sync_stats().replayed,
        old.max_correction()
    );
    assert!(new.client.sync_stats().replayed > 100);
    assert!(
        new.max_correction() <= 0.05,
        "{:.3} m",
        new.max_correction()
    );
    assert!(
        new.own_step_max < 0.02,
        "own step {:.3} m",
        new.own_step_max
    );
}

/// The own rider is drawn without a step when a snapshot corrects it (O4):
/// on the *bad* profile the physics takes every correction at once, the
/// drawn rider moves on smoothly and never snaps.
#[test]
fn own_corrections_are_drawn_without_a_step() {
    let mut r = Rig::new(3, false);
    r.down = Some(Link::new(Profile::bad(), 21));
    r.up = Some(Link::new(Profile::bad(), 22));
    r.ride(60.0, 10.0, |t| 220.0 + 80.0 * (t / 5.0).sin());
    let s = r.client.sync_stats();
    eprintln!(
        "OWN bad: corrections max {:.3} m, drawn step max {:.4} m, {s:?}",
        r.max_correction(),
        r.own_step_max
    );
    assert_eq!(s.own_snapped, 0, "{s:?}");
    assert!(r.own_step_max < 0.03, "own step {:.3} m", r.own_step_max);
}

/// A split snapshot with a part lost (spec 6.2.1 T2): only that part's
/// riders miss a tick – nobody stops, vanishes or jumps.
#[test]
fn a_lost_part_only_costs_its_riders_a_tick() {
    let mut h = Harness::new(60, false);
    h.ride(250.0, 3.0);
    let own = h.client.rider_id().unwrap();
    let mut prev: BTreeMap<RiderId, f64> = BTreeMap::new();
    let mut dropped = 0;
    let mut worst: f64 = 0.0;
    for k in 0..200 {
        h.time_s += ocw_core::SIM_DT;
        if (h.time_s * 4.0).fract() < 0.02
            && let Some(s) = h.client.on_device_event(power(250.0, h.time_s))
        {
            h.send(&s);
        }
        h.server.tick();
        for (c, m) in h.server.take_directed() {
            if c != h.conn {
                continue;
            }
            // Every 7th tick: its second part is lost.
            if let Ok(S::Snapshot(s)) = decode_server(&m)
                && s.parts > 1
                && s.part == 1
                && (s.server_tick / 5) % 7 == 0
            {
                dropped += 1;
                continue;
            }
            h.receive(&m);
        }
        h.client.predict_step();
        let view = h.client.view(h.time_s, 1.0);
        if k > 20 {
            assert_eq!(view.len(), 61, "everyone drawn at {k}");
        }
        for v in view.iter().filter(|v| v.id != own) {
            if let Some(p) = prev.insert(v.id, v.state.distance) {
                worst = worst.max((v.state.distance - p - v.state.speed * ocw_core::SIM_DT).abs());
            }
        }
    }
    assert!(dropped >= 4, "{dropped} parts dropped");
    assert!(h.client.sync_stats().merged > 20);
    assert!(worst < 0.05, "a step of {worst:.3} m");
}

/// The late junction rows (spec 6.2.1 P1 / P2 / P3) on the grid's first
/// junction (vertex 2, 250 m ahead): `hold_turn` – the turn intent on the
/// stream is lost (never sent) and only the samples' copy goes; `stall` –
/// everything up is held from the choice until `release_before_m` before
/// the junction, then the stream's intent comes.
struct Late {
    h: Harness,
    at: f64,
    step: u64,
    wanted: (usize, bool),
    /// The server's path updates held back (the stream stalled) while
    /// set.
    hold_paths: bool,
    held: Vec<Vec<u8>>,
}

impl Late {
    fn new() -> Self {
        let mut h = Harness::free(0);
        h.ride(250.0, 1.0);
        h.client.set_autodrive(true);
        if let Some(m) = h.client.steer_message(h.time_s) {
            h.send(&m);
        }
        // Up to the junction's overlay (150 m before it).
        for _ in 0..2000 {
            h.ride(250.0, 0.05);
            if h.client.junction_active() {
                break;
            }
        }
        let (j, at) = h.client.next_junction().expect("a junction ahead");
        assert!(j.exits.len() >= 2, "{j:?}");
        let i = (j.default + 1) % j.exits.len();
        let wanted = (j.exits[i].edge, j.exits[i].forward);
        let step = h
            .client
            .free
            .as_ref()
            .unwrap()
            .own
            .as_ref()
            .unwrap()
            .next_index();
        h.client.choose_exit(i).unwrap();
        Self {
            h,
            at,
            step,
            wanted,
            hold_paths: false,
            held: Vec::new(),
        }
    }

    fn deliver(&mut self, m: Vec<u8>) {
        if self.hold_paths && matches!(decode_server(&m), Ok(S::Path(_))) {
            self.held.push(m);
        } else {
            self.h.receive(&m);
        }
    }

    fn server_exit(&self) -> Option<(usize, bool)> {
        let own = self.h.client.rider_id().unwrap();
        let p = self.h.server.session().path(own)?;
        exit_of(p, self.step)
    }

    fn client_exit(&self) -> Option<(usize, bool)> {
        exit_of(self.h.client.free.as_ref()?.own.as_ref()?, self.step)
    }

    /// Steps the server and the client without sending anything up
    /// (the uplink held) until the server's rider is `before_m` before the
    /// junction; the server's messages still come down.
    fn hold_up_until(&mut self, before_m: f64) {
        let own = self.h.client.rider_id().unwrap();
        for _ in 0..3000 {
            let d = self.h.server.session().rider_state(own).unwrap().distance;
            if self.at - d <= before_m {
                return;
            }
            self.h.time_s += ocw_core::SIM_DT;
            let out = self.h.server.tick();
            let conn = self.h.conn;
            let mine: Vec<Vec<u8>> = self
                .h
                .server
                .take_directed()
                .into_iter()
                .filter(|(c, _)| *c == conn)
                .map(|(_, m)| m)
                .collect();
            for m in out.into_iter().chain(mine) {
                self.deliver(m);
            }
            self.h.client.predict_step();
        }
        panic!("never reached {before_m} m before the junction");
    }
}

fn exit_of(path: &RidePath, index: u64) -> Option<(usize, bool)> {
    if index < path.first_index() || index >= path.next_index() {
        return None;
    }
    match path.segments_from(index).first()? {
        ocw_world::Segment::Edge { edge, from_m, to_m } => Some((*edge, to_m >= from_m)),
        ocw_world::Segment::Turnaround(_) | ocw_world::Segment::Track(_) => None,
    }
}

/// P1: the stream's turn intent is lost at the lock point (never sent);
/// the copy in the samples brings the choice in time – the server takes
/// it and the client's path is never swapped.
#[test]
fn a_junction_choice_comes_with_the_samples_when_the_stream_stalls() {
    let mut l = Late::new();
    // The intent is made (and noted for the samples) but the stream's
    // copy never reaches the server.
    assert!(l.h.client.turn_message().is_some());
    // Ridden on past the junction (samples only).
    let own = l.h.client.rider_id().unwrap();
    for _ in 0..1000 {
        l.h.ride(250.0, 0.05);
        if l.h.server.session().rider_state(own).unwrap().distance > l.at + 5.0 {
            break;
        }
    }
    assert_eq!(
        l.server_exit(),
        Some(l.wanted),
        "the server took the choice"
    );
    assert_eq!(l.client_exit(), Some(l.wanted));
    assert_eq!(l.h.client.sync_stats().swerves, 0);
    assert_eq!(l.h.client.sync_stats().path_snaps, 0);
}

/// P2: everything up is held from the choice until the server has locked
/// the junction (past its lock point: straight on, the default, locks
/// 12 m before it since the late lock of spec 2.2.1) but the rider is
/// still more than 10.5 m before it: the late intent (chosen before the
/// client's lock point) re-locks the junction – the server rides the
/// choice, the client's path is never swapped.
#[test]
fn a_late_choice_within_the_grace_relocks_the_junction() {
    let mut l = Late::new();
    let msg = l.h.client.turn_message().expect("an intent");
    l.hold_up_until(11.0);
    let default_taken = l.server_exit();
    assert!(
        default_taken.is_some() && default_taken != Some(l.wanted),
        "the server locked the default first: {default_taken:?}"
    );
    l.h.send(&msg);
    assert_eq!(l.server_exit(), Some(l.wanted), "re-locked with the choice");
    for _ in 0..40 {
        l.h.ride(250.0, 0.05);
    }
    assert_eq!(l.server_exit(), Some(l.wanted));
    assert_eq!(l.client_exit(), Some(l.wanted));
    assert_eq!(l.h.client.sync_stats().swerves, 0);
    // Taken late: nothing told, nothing logged (decision of 2026-12-21).
    assert_eq!(l.h.client.sync_stats().turns_not_taken, 0);
    assert_eq!(l.h.client.missed_turn_notice(l.h.time_s), None);
    assert_eq!(l.h.server.turns_refused().total(), 0);
}

/// Runs the server and the client `ticks` ticks without sending anything
/// up, the held paths given to the client at tick `release` (the stream
/// stalled); returns the notices the client showed meanwhile.
fn run_held(l: &mut Late, ticks: usize, release: usize) -> Vec<String> {
    let mut notices = Vec::new();
    for k in 0..ticks {
        l.h.time_s += ocw_core::SIM_DT;
        let out = l.h.server.tick();
        let conn = l.h.conn;
        let mine: Vec<Vec<u8>> =
            l.h.server
                .take_directed()
                .into_iter()
                .filter(|(c, _)| *c == conn)
                .map(|(_, m)| m)
                .collect();
        for m in out.into_iter().chain(mine) {
            l.deliver(m);
        }
        if k == release {
            l.hold_paths = false;
            for m in std::mem::take(&mut l.held) {
                l.h.receive(&m);
            }
        }
        l.h.client.predict_step();
        if let Some(n) = l.h.client.missed_turn_notice(l.h.time_s)
            && !notices.contains(&n)
        {
            notices.push(n);
        }
    }
    notices
}

/// P3, the decision of 2026-12-21: a choice made but never sent (the
/// prediction rides it, the server never hears of it) – the server takes
/// the default and the client swerves onto it when its path comes, but
/// no "too late" notice shows: there was no choice the server refused.
#[test]
fn a_default_exit_swap_tells_nothing() {
    let mut l = Late::new();
    // No turn message: the choice stays on the client.
    l.hold_paths = true;
    l.hold_up_until(8.0);
    assert_ne!(l.server_exit(), Some(l.wanted), "the server's default");
    let notices = run_held(&mut l, 200, 80);
    let s = l.h.client.sync_stats();
    assert_eq!(l.client_exit(), l.server_exit(), "the server's road");
    assert!(s.swerves + s.path_snaps >= 1, "a path change: {s:?}");
    assert_eq!(s.default_exits, 1, "{s:?}");
    assert_eq!(s.turns_not_taken, 0, "{s:?}");
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(l.h.server.turns_refused().total(), 0);
}

/// The server logs a choice that came after the rider passed its
/// junction (spec 6.2.1 P2, *A refused choice is logged*): the reason
/// `junction_passed`, the exits chosen and taken, the distance (past the
/// junction) – and the client, whose path the server's replaces, is told.
#[test]
fn a_choice_after_the_junction_is_logged_as_passed() {
    let mut l = Late::new();
    let msg = l.h.client.turn_message().expect("an intent");
    l.hold_paths = true;
    l.hold_up_until(-3.0);
    l.h.send(&msg);
    let refused = l.h.server.turns_refused();
    assert_eq!(refused.total(), 1);
    assert_eq!(refused.of(ocw_sim::RefuseReason::JunctionPassed), 1);
    let r = refused.recent().last().unwrap().clone();
    assert_eq!(r.rider, l.h.client.rider_id().unwrap());
    assert!(r.to_junction_m.unwrap() <= -3.0, "{r:?}");
    assert_ne!(r.chosen_exit, r.taken_exit, "{r:?}");
    assert!(r.chosen_at_m.is_some() && r.speed.unwrap() > 1.0, "{r:?}");
    // The samples' copies of the same intent are not counted again.
    l.h.ride(250.0, 1.0);
    assert_eq!(l.h.server.turns_refused().total(), 1);
}

/// P3: the choice comes too late even for the grace (the rider within 12
/// m of the junction): the server's road stands; when its path reaches the
/// client after the junction (the stream stalled ~1 s), the rider swerves
/// onto the server's road – no snap below 15 m – and is told.
#[test]
fn a_forced_path_mismatch_is_blended_not_snapped() {
    let mut l = Late::new();
    let msg = l.h.client.turn_message().expect("an intent");
    // The server's path held back from its lock until ~1 s after the
    // junction (the stream stalled); the snapshots flow.
    l.hold_paths = true;
    l.hold_up_until(8.0);
    l.h.send(&msg);
    assert_ne!(
        l.server_exit(),
        Some(l.wanted),
        "too late: the server's road"
    );
    let mut prev: Option<[f64; 3]> = None;
    let mut worst: f64 = 0.0;
    for k in 0..200 {
        l.h.time_s += ocw_core::SIM_DT;
        let out = l.h.server.tick();
        let conn = l.h.conn;
        let mine: Vec<Vec<u8>> =
            l.h.server
                .take_directed()
                .into_iter()
                .filter(|(c, _)| *c == conn)
                .map(|(_, m)| m)
                .collect();
        for m in out.into_iter().chain(mine) {
            l.deliver(m);
        }
        if k == 80 {
            l.hold_paths = false;
            for m in std::mem::take(&mut l.held) {
                l.h.receive(&m);
            }
        }
        l.h.client.predict_step();
        // The drawn own place in the plane: no step beyond its speed.
        let v = &l.h.client.view(l.h.time_s, 1.0)[0];
        let p = l.h.client.track().sample(v.state.distance);
        let at = p.offset_position(v.state.lateral_offset);
        if let Some(q) = prev {
            let step = (at[0] - q[0]).hypot(at[2] - q[2]);
            worst = worst.max(step - v.state.speed * ocw_core::SIM_DT);
        }
        prev = Some(at);
    }
    let s = l.h.client.sync_stats();
    assert_eq!(l.client_exit(), l.server_exit(), "the server's road");
    assert!(s.swerves + s.path_snaps >= 1, "{s:?}");
    if s.path_snaps == 0 {
        // A swerve at the cap: at most ~0.4 m more than its speed in a
        // tick (the lateral part at 1 m/s and the turn of the road).
        assert!(worst < 0.5, "a step of {worst:.2} m");
    }
    // Told which road the server took (decision of 2026-12-21), counted.
    let notice = l.h.client.notice().unwrap_or_default();
    assert!(
        notice.starts_with("Your turn reached the server too late \u{2013} it took "),
        "{notice}"
    );
    assert_eq!(s.turns_not_taken, 1, "{s:?}");
    assert_eq!(l.h.client.sync_json()["turns_not_taken"], 1);
    // And the server logged and counted the refusal: too close.
    let refused = l.h.server.turns_refused();
    assert_eq!(refused.of(ocw_sim::RefuseReason::TooClose), 1);
    assert_eq!(refused.total(), 1);
    let r = refused.recent().last().unwrap();
    assert_eq!(r.rider, l.h.client.rider_id().unwrap());
    let to = r.to_junction_m.unwrap();
    assert!(to > 0.0 && to <= ocw_sim::session::RELOCK_MARGIN_M, "{r:?}");
    assert!(r.lock_m.is_some() && r.junction_m.is_some(), "{r:?}");
    assert!(
        r.chosen_exit.is_some() && r.chosen_exit != r.taken_exit,
        "{r:?}"
    );
}
