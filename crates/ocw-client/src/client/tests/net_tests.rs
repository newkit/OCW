//! Other riders under packet loss, delay and reordering (spec 6.2.1 N1 –
//! N5): `ClientCore` rides against the in-memory `GameServer` through the
//! seeded simulated network ([`ocw_server::netsim`]), and the measures
//! compare every frame's drawn riders with what the server really sent.
//!
//! Measured per run (60 frames a second, the server ticking on its own
//! clock, 7 ms out of phase, as `motion_probe` does):
//! - **jump**: how far a remote rider moved in a frame beyond its own
//!   movement (|drawn step − true speed × frame time|; m);
//! - **stops**: frames in which a remote rider stood although the server
//!   had it riding, and the longest such stop (s);
//! - **error**: drawn minus true distance at the playback time (m), and
//!   after an outage the time until every rider is within 1 m again;
//! - the own rider's corrections above 0.25 m and snaps above 5 m, the
//!   playback delay, the stale snapshots dropped.
//!
//! `cargo test -p ocw-client net_diagnosis_numbers -- --ignored
//! --nocapture` prints the table that 6.2.1 *Diagnosis* records.

use std::collections::BTreeMap;

use ocw_server::netsim::{Channel, Link, Profile};

use super::*;

/// Everyone's power (W).
const WATTS: f64 = 400.0;

/// What a run measured (see the module docs).
#[derive(Debug, Clone, Default)]
pub(super) struct NetRun {
    pub frames: u64,
    pub max_jump_m: f64,
    pub p99_jump_m: f64,
    pub stop_frames: u64,
    pub longest_stop_s: f64,
    pub max_error_m: f64,
    /// After the last outage: until every remote rider is within 1 m of
    /// the truth (s; `None`: no outage, or never).
    pub recovered_s: Option<f64>,
    /// The largest jump from the outage's end to 2 s after it (m).
    pub outage_jump_m: f64,
    pub own_corrections: u32,
    pub own_snaps: u32,
    pub stale: u64,
    pub delay_ms_mean: f64,
    pub delay_ms_max: f64,
    pub speed_mps: f64,
    /// When the largest jump came (s after the start) and whether that
    /// rider was drawn towards the present (6.2.1 Q3).
    pub max_jump_at_s: f64,
    pub max_jump_near: bool,
    /// The client's blends and snaps of the others (6.2.1 R4, R5).
    pub blended: u64,
    pub snapped: u64,
    /// Older snapshots put in their place (6.2.1 R1).
    pub reordered: u64,
    /// The longest a rider was guessed beyond its data (s; 6.2.1 R3).
    pub guessed_max_s: f64,
    /// The largest target delay (ms; after the first 12 s).
    pub target_ms_max: f64,
}

impl NetRun {
    pub fn line(&self, name: &str) -> String {
        format!(
            "NET {name:<22} jump max {:.2} m (at {:.1} s{}) p99 {:.3} m | blended {} snapped {} | stops {} frames, longest {:.2} s | error max {:.2} m | recovered {} (jump {:.2} m) | guessed {:.2} s | own corr>0.25 {} snaps {} | stale {} | delay {:.0}/{:.0} ms | {:.1} m/s",
            self.max_jump_m,
            self.max_jump_at_s,
            if self.max_jump_near { ", near" } else { "" },
            self.p99_jump_m,
            self.blended,
            self.snapped,
            self.stop_frames,
            self.longest_stop_s,
            self.max_error_m,
            self.recovered_s
                .map_or("-".to_owned(), |s| format!("{s:.2} s")),
            self.outage_jump_m,
            self.guessed_max_s,
            self.own_corrections,
            self.own_snaps,
            self.stale,
            self.delay_ms_mean,
            self.delay_ms_max,
            self.speed_mps,
        )
    }
}

/// The true rider states the server sent, by tick.
#[derive(Default)]
struct Truth(BTreeMap<u64, BTreeMap<RiderId, RiderState>>);

impl Truth {
    fn record(&mut self, bytes: &[u8]) -> Option<u64> {
        let Ok(S::Snapshot(s)) = ocw_protocol::decode_server(bytes) else {
            return None;
        };
        self.0.insert(
            s.server_tick,
            s.riders.iter().map(ocw_protocol::dequantize).collect(),
        );
        Some(s.server_tick)
    }

    /// Rider `id` at the fractional `tick` (linear between snapshots).
    fn at(&self, id: RiderId, tick: f64) -> Option<RiderState> {
        let a = self
            .0
            .range(..=tick.floor() as u64)
            .next_back()
            .and_then(|(t, s)| Some((*t, *s.get(&id)?)))?;
        let Some((tb, sb)) = self
            .0
            .range(tick.floor() as u64 + 1..)
            .next()
            .and_then(|(t, s)| Some((*t, *s.get(&id)?)))
        else {
            // Beyond the newest: on at its speed (the server's present).
            let ahead = (tick - a.0 as f64).max(0.0) * ocw_core::SIM_DT;
            return Some(RiderState {
                distance: a.1.distance + a.1.speed * ahead,
                ..a.1
            });
        };
        let f = ((tick - a.0 as f64) / (tb - a.0) as f64).clamp(0.0, 1.0);
        Some(RiderState {
            distance: a.1.distance + (sb.distance - a.1.distance) * f,
            speed: a.1.speed + (sb.speed - a.1.speed) * f,
            ..a.1
        })
    }
}

/// Where the others ride: beside the own rider (in a bunch, drawn in the
/// extrapolated present, 6.2.1 Q3) or far ahead of it (drawn in the past
/// at the playback time).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Bunch {
    Near,
    Far,
}

/// Rides `seconds` (after 20 s of warm-up on a clean link) with four
/// others at a steady 400 W, the snapshots through `profile` (seeded),
/// the rider's samples on a clean uplink; the own rider rides with them
/// ([`Bunch::Near`]) or at 120 W, soon far behind ([`Bunch::Far`]).
/// Outages in the profile count from the warm-up's end.
pub(super) fn net_run_at(mut profile: Profile, seed: u64, seconds: f64, bunch: Bunch) -> NetRun {
    let own_watts = match bunch {
        Bunch::Near => WATTS,
        Bunch::Far => 120.0,
    };
    let server = GameServer::new(
        route(),
        ServerConfig {
            bots: 4,
            start_m: 0.0,
            allow_dev_commands: true,
            ..Default::default()
        },
    );
    let mut h = Harness::with(
        server,
        ClientCore::new(route(), "Ada Rider", RiderProfile::default()),
    );
    // The others ride at a steady 400 W in their own lanes: about 40 km/h
    // on the test loop's gentle hills (6.2.1's numbers are at 40 km/h).
    let bots = h.server.session().bots();
    for (i, id) in bots.iter().enumerate() {
        let lane = -2.4 + 1.6 * i as f32;
        h.send(&encode(&ocw_protocol::client_message(C::Dev(
            v1::DevCommand {
                cmd: Some(v1::dev_command::Cmd::BotBike(v1::BotBike {
                    rider_id: id.0,
                    power_w: Some(WATTS as f32),
                    lane_m: Some(lane),
                    ..Default::default()
                })),
            },
        ))));
    }
    h.ride(own_watts, 20.0);
    let start = h.time_s;
    for o in &mut profile.outages {
        o.0 += start;
    }
    let outage_end = profile
        .outages
        .iter()
        .map(|(s, l)| s + l)
        .fold(None, |m: Option<f64>, e| Some(m.map_or(e, |m| m.max(e))));
    let mut down = Link::new(profile, seed);
    let frame_hz = 60.0;
    let dt = 1.0 / frame_hz;
    let mut t = h.time_s;
    let mut server_clock = t + 0.007;
    // The server's tick: counted here, set by its snapshots.
    let mut server_tick = 0.0;
    let mut acc = 0.0;
    let mut last_sample = t;
    let mut truth = Truth::default();
    let mut prev: BTreeMap<RiderId, f64> = BTreeMap::new();
    let mut standing: BTreeMap<RiderId, f64> = BTreeMap::new();
    let mut jumps = Vec::new();
    let mut run = NetRun::default();
    let mut delay_sum = 0.0;
    let mut speed_sum = (0.0, 0u64);
    let mut last_bad: Option<f64> = None;
    let stale0 = h.client.stats().stale_snapshots;
    let send = |down: &mut Link, at: f64, m: Vec<u8>| {
        let ch = if ocw_server::wire::server_unreliable(&m) {
            Channel::Datagram
        } else {
            Channel::Stream
        };
        down.send(at, ch, m);
    };
    for _ in 0..(seconds * frame_hz) as usize {
        t += dt;
        h.time_s = t;
        while server_clock <= t {
            server_tick += 1.0;
            let out = h.server.tick();
            // Compact snapshots go to each client on its own (spec 6.2.1
            // T1).
            let mine = h
                .server
                .take_directed()
                .into_iter()
                .filter(|(c, _)| *c == h.conn)
                .map(|(_, m)| m);
            for m in out.into_iter().chain(mine) {
                if let Some(tick) = truth.record(&m) {
                    server_tick = tick as f64;
                }
                send(&mut down, server_clock, m);
            }
            server_clock += ocw_core::SIM_DT;
        }
        for (_, m) in down.receive(t) {
            let before = h.client.stats().snapshots;
            h.receive(&m);
            if h.client.stats().snapshots > before {
                let e = h.client.prediction_error().abs();
                run.own_corrections += u32::from(e > 0.25);
                run.own_snaps += u32::from(e > ocw_sim::prediction::SNAP_THRESHOLD_M);
            }
        }
        if t - last_sample >= 0.25 {
            last_sample = t;
            if let Some(s) = h.client.on_device_event(power(own_watts, t)) {
                for reply in h.server.handle(h.conn, &s) {
                    send(&mut down, t, reply);
                }
            }
        }
        acc += dt;
        while acc >= ocw_core::SIM_DT - 1e-9 {
            h.client.predict_step();
            acc -= ocw_core::SIM_DT;
        }
        // A sample when none went for 100 ms (spec 6.2.1 O1).
        if let Some(s) = h.client.heartbeat() {
            for reply in h.server.handle(h.conn, &s) {
                send(&mut down, t, reply);
            }
        }
        let all = h.client.view(t, acc.max(0.0) / ocw_core::SIM_DT);
        let playback = h.client.others_playback_tick(t);
        // The server's tick now (exact, the harness's clock), minus the
        // nominal delay: the speed the rider rides at, as drawn.
        let nominal = server_tick + 1.0 - (server_clock - t) / ocw_core::SIM_DT - 6.0;
        let delay = h.client.others_delay_s(t);
        delay_sum += delay;
        // After the first 12 s: the window of arrivals (10 s) holds only
        // the profile's then, not the clean warm-up's.
        if t - start > 12.0 {
            run.delay_ms_max = run.delay_ms_max.max(delay * 1000.0);
            run.target_ms_max = run
                .target_ms_max
                .max(h.client.others_target_delay_s() * 1000.0);
        }
        run.frames += 1;
        run.guessed_max_s = run.guessed_max_s.max(h.client.others_guessed_s(t));
        let mut bad = false;
        for o in &all[1..] {
            let d = o.state.distance;
            let Some(v) = truth.at(o.id, nominal).map(|s| s.speed) else {
                continue;
            };
            speed_sum.0 += v;
            speed_sum.1 += 1;
            if let Some(p) = prev.insert(o.id, d) {
                let step = d - p;
                let jump = (step - v * dt).abs();
                jumps.push(jump);
                if jump > run.max_jump_m {
                    run.max_jump_m = jump;
                    run.max_jump_at_s = t - start;
                    run.max_jump_near =
                        h.client.other_drawn_tick(o.id, t).unwrap_or(playback) > playback + 0.5;
                }
                if outage_end.is_some_and(|e| t > e && t < e + 2.0) {
                    run.outage_jump_m = run.outage_jump_m.max(jump);
                }
                if step.abs() < 1e-6 && v > 1.0 {
                    run.stop_frames += 1;
                    let since = standing.entry(o.id).or_insert(t - dt);
                    run.longest_stop_s = run.longest_stop_s.max(t - *since);
                } else {
                    standing.remove(&o.id);
                }
            }
            let drawn_at = h.client.other_drawn_tick(o.id, t).unwrap_or(playback);
            if let Some(tr) = truth.at(o.id, drawn_at) {
                let err = (d - tr.distance).abs();
                run.max_error_m = run.max_error_m.max(err);
                bad |= err > 1.0;
            }
        }
        if bad {
            last_bad = Some(t);
        }
    }
    if let Some(end) = outage_end {
        run.recovered_s = Some(last_bad.map_or(0.0, |b| (b - end).max(0.0)));
    }
    jumps.sort_by(f64::total_cmp);
    run.p99_jump_m = jumps
        .get(jumps.len() * 99 / 100)
        .copied()
        .unwrap_or_default();
    run.delay_ms_mean = delay_sum / run.frames.max(1) as f64 * 1000.0;
    run.speed_mps = speed_sum.0 / speed_sum.1.max(1) as f64;
    run.stale = h.client.stats().stale_snapshots - stale0;
    run.blended = h.client.stats().blended;
    run.snapped = h.client.stats().snapped;
    run.reordered = h.client.stats().reordered_snapshots;
    run
}

/// A LAN with snapshots lost: `n` in a row (an outage of n × 100 ms) at
/// 10 s.
fn lost(n: u32) -> Profile {
    Profile {
        name: "lost",
        ..Profile::outage(10.033, f64::from(n) * 0.1)
    }
}

/// 50 – 300 ms one way (175 ± 125 ms).
fn jitter_50_300() -> Profile {
    Profile {
        name: "jitter-50-300",
        latency_s: 0.175,
        jitter_s: 0.125,
        ..Profile::lan()
    }
}

/// Every case of 6.2.1's diagnosis, seeded.
pub(super) fn cases() -> Vec<(&'static str, Profile, u64, f64)> {
    vec![
        ("lan", Profile::lan(), 1, 30.0),
        ("lost-1", lost(1), 2, 20.0),
        ("lost-3", lost(3), 3, 20.0),
        ("lost-10 (outage 1 s)", lost(10), 4, 20.0),
        ("outage 3 s", lost(30), 5, 20.0),
        ("jitter 50-300 ms", jitter_50_300(), 6, 30.0),
        ("reordering 10 % + dup", Profile::reordering(), 7, 30.0),
        ("reference 5 % + 80±40", Profile::reference(), 8, 60.0),
    ]
}

/// The numbers for 6.2.1 *Diagnosis* (`--ignored --nocapture`).
#[test]
#[ignore]
fn net_diagnosis_numbers() {
    for bunch in [Bunch::Near, Bunch::Far] {
        for (name, p, seed, s) in cases() {
            let r = net_run_at(p, seed, s, bunch);
            eprintln!("{} [{bunch:?}]", r.line(name));
        }
    }
}

/// The checks of 6.2.1's pass / fail table for the others that every
/// impaired profile must pass: no jump over 0.3 m in a frame beyond the
/// rider's own movement, no stop while the server has it riding.
fn smooth(r: &NetRun, what: &str) {
    assert!(r.max_jump_m <= 0.3, "{what}: a jump: {r:?}");
    assert_eq!(r.stop_frames, 0, "{what}: a stop: {r:?}");
    assert_eq!(r.own_snaps, 0, "{what}: an own snap: {r:?}");
}

/// N4: 1, 3 and 10 snapshots lost in a row at 40 km/h – the others ride
/// on (guessed along their path) and the data comes back without a jump;
/// after 1 s of guessing at a steady speed within 0.25 m.
/// Before (v7.72, N1): a stop of 50 / 250 / 950 ms and a jump of 0.65 /
/// 2.68 / 9.83 m.
#[test]
fn lost_snapshots_neither_stop_nor_jump_the_others() {
    for (n, seed) in [(1, 2), (3, 3), (10, 4)] {
        for bunch in [Bunch::Near, Bunch::Far] {
            let r = net_run_at(lost(n), seed, 20.0, bunch);
            let what = format!("{n} lost, {bunch:?}");
            smooth(&r, &what);
            assert!(r.max_error_m <= 0.25, "{what}: {r:?}");
            assert_eq!(r.snapped, 0, "{what}: {r:?}");
            // The data really stopped: the riders were guessed.
            let gap = f64::from(n) * 0.1;
            assert!(r.guessed_max_s > gap - 0.15, "{what}: {r:?}");
        }
    }
}

/// N5: the reference profile (5 % loss, 80 ± 40 ms): smooth, the delay
/// adapted to the jitter but at most 250 ms. Before (N1): jumps up to
/// 1.96 m, 2248 frames standing in 60 s.
#[test]
fn the_reference_profile_is_smooth() {
    for bunch in [Bunch::Near, Bunch::Far] {
        let r = net_run_at(Profile::reference(), 8, 40.0, bunch);
        let what = format!("reference, {bunch:?}");
        smooth(&r, &what);
        assert!(r.delay_ms_max <= 250.0, "{what}: {r:?}");
        assert!(r.delay_ms_mean > 150.0, "{what}: the delay grew: {r:?}");
    }
}

/// N3: on a LAN the others stay 120 ms behind and move as sent.
#[test]
fn a_lan_keeps_the_short_delay() {
    let r = net_run_at(Profile::lan(), 1, 20.0, Bunch::Far);
    assert!(r.max_jump_m <= 0.1 && r.stop_frames == 0, "{r:?}");
    assert!(r.delay_ms_max <= 150.0, "{r:?}");
}

/// N5: a 1 s outage – the others ride on, and afterwards everyone is
/// within 1 m of the truth within 0.5 s, without a snap. Before (N1): a
/// stop of 0.95 s and a jump of 9.83 m.
#[test]
fn after_a_one_second_outage_the_others_are_back_within_half_a_second() {
    for bunch in [Bunch::Near, Bunch::Far] {
        let r = net_run_at(lost(10), 4, 20.0, bunch);
        let what = format!("outage 1 s, {bunch:?}");
        smooth(&r, &what);
        assert!(r.recovered_s.is_some_and(|s| s <= 0.5), "{what}: {r:?}");
        assert!(r.outage_jump_m <= 0.3, "{what}: {r:?}");
        assert_eq!(r.snapped, 0, "{what}: {r:?}");
    }
}

/// A 3 s outage: the others ride on with the server's physics (spec 6.2.1
/// *The group rides on in a drop*) and are where the server has them when
/// it ends. Before, they rolled out to a stand in the 2nd second and were
/// put 15 – 17 m ahead at its end.
#[test]
fn a_three_second_outage_is_ridden_through() {
    for bunch in [Bunch::Near, Bunch::Far] {
        let r = net_run_at(lost(30), 5, 20.0, bunch);
        let what = format!("outage 3 s, {bunch:?}");
        smooth(&r, &what);
        assert!(r.recovered_s.is_some_and(|s| s <= 0.5), "{what}: {r:?}");
        assert_eq!(r.snapped, 0, "{what}: {r:?}");
        assert!(r.guessed_max_s > 2.8, "{what}: {r:?}");
    }
}

/// N2: reordered datagrams (10 % swaps) and duplicates (5 %): the older
/// snapshots are put in their place, not dropped, and nobody jumps.
/// Before (N1): 46 dropped, jumps up to 0.79 m.
#[test]
fn reordered_snapshots_are_used_in_their_place() {
    for bunch in [Bunch::Near, Bunch::Far] {
        let r = net_run_at(Profile::reordering(), 7, 30.0, bunch);
        let what = format!("reordering, {bunch:?}");
        smooth(&r, &what);
        assert!(r.reordered > 0, "{what}: {r:?}");
    }
}

/// N3: 50 – 300 ms of jitter: the delay grows to its 300 ms limit (the
/// target; the playback follows it at ≤ 5 %), the others never stop.
#[test]
fn heavy_jitter_grows_the_delay_to_its_limit() {
    let r = net_run_at(jitter_50_300(), 6, 30.0, Bunch::Far);
    assert!(r.target_ms_max > 290.0 && r.target_ms_max <= 300.5, "{r:?}");
    assert!(r.delay_ms_max > 250.0 && r.delay_ms_max <= 340.0, "{r:?}");
    assert_eq!(r.stop_frames, 0, "{r:?}");
    assert!(r.max_jump_m <= 0.3, "{r:?}");
}
