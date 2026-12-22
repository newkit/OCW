//! Compact and split snapshots, `RiderInfo` and the input ack (spec
//! 6.2.1 T1, T2, O1, O2): what the server keeps per connection and per
//! rider for the clients that asked for compact snapshots
//! (`Hello.compact_snapshots`).
//!
//! - **T1 – compact snapshots.** A rider's name, bike, look, build hash
//!   and account leave the 10 Hz snapshot: they go in a reliable
//!   [`v1::RiderInfo`] when the rider joins or changes them, for every
//!   rider to a client that joins, and with `left` when a rider leaves.
//!   The clock and the weather go once a second and on a change.
//! - **T2 – split, nearest first.** A compact snapshot larger than
//!   [`MAX_PART_BYTES`] goes as several snapshots of the same tick (`part`
//!   / `parts`), the riders nearest the receiver first; riders farther
//!   than [`FAR_M`] come only every [`FAR_EVERY`]th snapshot (each at
//!   least once a second, round-robin by rider id).
//! - **O1 / O2 – inputs.** The redundant inputs of the samples are
//!   applied in seq order (each once, [`InputLog`] counts them), and the
//!   client tick of the newest input applied is noted: the own rider's
//!   update carries `input_client_tick`.
//!
//! Older clients (no `compact_snapshots`) get the full snapshot as before.

use std::collections::{BTreeMap, BTreeSet};

use ocw_core::RiderId;
use ocw_protocol::v1;
use prost::Message;

/// The largest compact snapshot sent in one piece (bytes): below a QUIC
/// datagram of the first packets (1,200 bytes less the headers) and the
/// browser's WebTransport datagram (Chromium ~1,150 less the session id).
pub const MAX_PART_BYTES: usize = 1100;
/// What the `ServerMessage` around a snapshot adds (its oneof tag and
/// length; bytes).
const WRAPPER_BYTES: usize = 4;
/// Riders farther than this from the receiver (m) come at a lower rate
/// when a snapshot has to be split (spec 6.3's interest management).
pub const FAR_M: f64 = 500.0;
/// … every this many snapshots (2 Hz at 10 Hz: each at least once a
/// second).
pub const FAR_EVERY: u64 = 5;
/// The clock and the weather go in a compact snapshot every this many
/// server ticks (1 Hz) and on a change.
pub const SESSION_STATE_TICKS: u64 = 50;
/// The inputs the ack's clock relation is taken from (server ticks: 2 s).
pub const ACK_WINDOW_TICKS: u64 = 100;

/// What a rider's samples did on the server (spec 6.2.1 O1): the inputs
/// applied (each seq once) and those never seen (a gap in the seqs).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InputLog {
    /// Seqs applied.
    pub applied: u64,
    /// Seqs skipped (never arrived, not even as a redundant copy).
    pub missed: u64,
    /// The newest seq applied.
    pub last_seq: u32,
}

/// The server's bookkeeping for compact clients and the input ack.
#[derive(Debug, Default)]
pub struct Compact {
    /// Connections that take compact snapshots.
    conns: BTreeSet<crate::ConnectionId>,
    /// The `RiderInfo` last sent for each rider.
    infos: BTreeMap<RiderId, v1::RiderInfo>,
    /// The clock's and the weather's change keys as last sent.
    clock_key: Option<Vec<u8>>,
    weather_key: Option<Vec<u8>>,
    /// The change keys of the connections' own weather messages (the
    /// weather by region, spec 4.7.5 W6 (b)).
    own_weather_keys: BTreeMap<crate::ConnectionId, Vec<u8>>,
    /// Each rider's input ack: the client tick minus the server tick each
    /// input of the last [`ACK_WINDOW_TICKS`] was applied at, by server
    /// tick. The ack takes the largest (the input that came fastest): a
    /// sample that came late (jitter) must not move the client's whole
    /// timeline – the server applied it late, that is all.
    acks: BTreeMap<RiderId, std::collections::VecDeque<(u64, i64)>>,
    /// Each rider's inputs.
    inputs: BTreeMap<RiderId, InputLog>,
    /// The newest steering intent seq taken per rider (stream or copy).
    steer_seq: BTreeMap<RiderId, u32>,
}

impl Compact {
    pub fn set(&mut self, conn: crate::ConnectionId, on: bool) {
        if on {
            self.conns.insert(conn);
        } else {
            self.conns.remove(&conn);
        }
    }

    pub fn is_compact(&self, conn: crate::ConnectionId) -> bool {
        self.conns.contains(&conn)
    }

    pub fn any(&self) -> bool {
        !self.conns.is_empty()
    }

    pub fn forget_connection(&mut self, conn: crate::ConnectionId) {
        self.conns.remove(&conn);
        self.own_weather_keys.remove(&conn);
    }

    pub fn forget_rider(&mut self, rider: RiderId) {
        self.acks.remove(&rider);
        self.inputs.remove(&rider);
        self.steer_seq.remove(&rider);
    }

    /// The infos of every rider now (for a client that joins).
    pub fn all_infos(updates: &[v1::RiderUpdate]) -> Vec<v1::RiderInfo> {
        updates.iter().map(ocw_protocol::rider_info).collect()
    }

    /// The `RiderInfo`s to send this tick: every rider whose info changed
    /// (or is new) and a `left` for every rider gone. `updates`: the full
    /// updates of the riders everybody sees (no Echo riders).
    pub fn changed_infos(&mut self, updates: &[v1::RiderUpdate]) -> Vec<v1::RiderInfo> {
        let mut out = Vec::new();
        let now: BTreeSet<RiderId> = updates.iter().map(|u| RiderId(u.rider_id)).collect();
        let gone: Vec<RiderId> = self
            .infos
            .keys()
            .filter(|id| !now.contains(id))
            .copied()
            .collect();
        for id in gone {
            self.infos.remove(&id);
            out.push(v1::RiderInfo {
                rider_id: id.0,
                left: true,
                ..Default::default()
            });
        }
        for u in updates {
            let mut info = ocw_protocol::rider_info(u);
            // The account comes once a second in the full snapshot: an
            // empty one is "not in this snapshot", not a change.
            let id = RiderId(u.rider_id);
            if info.account_id.is_empty()
                && let Some(old) = self.infos.get(&id)
            {
                info.account_id.clone_from(&old.account_id);
            }
            if self.infos.get(&id) != Some(&info) {
                self.infos.insert(id, info.clone());
                out.push(info);
            }
        }
        out
    }

    /// The infos as last sent (a joining compact client gets them all).
    pub fn known_infos(&self) -> Vec<v1::RiderInfo> {
        self.infos.values().cloned().collect()
    }

    /// Whether the clock and the weather go in this tick's compact
    /// snapshot: once a second and whenever they changed (their keys: the
    /// messages without what moves on by itself).
    pub fn session_state_due(
        &mut self,
        tick: u64,
        clock: Option<&v1::WorldClock>,
        weather: Option<&v1::SessionWeather>,
    ) -> (bool, bool) {
        let clock_key = clock.map(|c| {
            let mut c = *c;
            c.world_unix_ms = 0;
            c.encode_to_vec()
        });
        // The regional cells are each connection's own
        // ([`Compact::own_weather_due`]).
        let weather_key = weather.map(|w| {
            weather_key(&v1::SessionWeather {
                cells: Vec::new(),
                strikes: w.strikes.clone(),
                real: w.real.clone(),
                ..*w
            })
        });
        let second = tick.is_multiple_of(SESSION_STATE_TICKS);
        let clock_due = second || clock_key != self.clock_key;
        let weather_due = second || weather_key != self.weather_key;
        self.clock_key = clock_key;
        self.weather_key = weather_key;
        (clock_due, weather_due)
    }

    /// The connections whose own weather message (`own`: every connection's
    /// while the weather differs by region) changed since the last call.
    pub fn own_weather_due(
        &mut self,
        own: &BTreeMap<crate::ConnectionId, v1::SessionWeather>,
    ) -> BTreeSet<crate::ConnectionId> {
        let keys: BTreeMap<_, _> = own.iter().map(|(c, w)| (*c, weather_key(w))).collect();
        let due = keys
            .iter()
            .filter(|(c, k)| self.own_weather_keys.get(c) != Some(k))
            .map(|(c, _)| *c)
            .collect();
        self.own_weather_keys = keys;
        due
    }

    /// The redundant and current inputs of a sample in seq order (each
    /// applied once by `apply`, which says whether it was new); notes the
    /// input ack of the newest one applied at server tick `tick`.
    pub fn apply_inputs(
        &mut self,
        rider: RiderId,
        tick: u64,
        mut inputs: Vec<(u32, u64, ocw_sim::RiderInput)>,
        mut apply: impl FnMut(u32, ocw_sim::RiderInput) -> bool,
    ) {
        inputs.sort_by_key(|(seq, _, _)| *seq);
        inputs.dedup_by_key(|(seq, _, _)| *seq);
        for (seq, client_tick, input) in inputs {
            if !apply(seq, input) {
                continue;
            }
            let log = self.inputs.entry(rider).or_default();
            if log.applied > 0 && seq > log.last_seq + 1 {
                log.missed += u64::from(seq - log.last_seq - 1);
            }
            log.applied += 1;
            log.last_seq = seq;
            if client_tick > 0 {
                let w = self.acks.entry(rider).or_default();
                w.push_back((tick, client_tick as i64 - tick as i64));
                while w.front().is_some_and(|(t, _)| t + ACK_WINDOW_TICKS < tick) && w.len() > 1 {
                    w.pop_front();
                }
            }
        }
    }

    /// Rider `rider`'s inputs on the server.
    pub fn input_log(&self, rider: RiderId) -> Option<InputLog> {
        self.inputs.get(&rider).copied()
    }

    /// The client tick rider `rider`'s state at server tick `tick`
    /// corresponds to (spec 6.2.1 O2); 0: no ack (an older client).
    pub fn input_client_tick(&self, rider: RiderId, tick: u64) -> u64 {
        self.acks
            .get(&rider)
            .and_then(|w| w.iter().map(|(_, off)| *off).max())
            .map_or(0, |off| (tick as i64 + off).max(0) as u64)
    }

    /// Whether a steering intent with `seq` is newer than any taken for
    /// `rider` (on the stream or as a copy in a sample, spec 6.2.1 O5);
    /// remembers it when it is.
    pub fn take_steer(&mut self, rider: RiderId, seq: u32) -> bool {
        let last = self.steer_seq.entry(rider).or_insert(0);
        if seq > *last {
            *last = seq;
            true
        } else {
            false
        }
    }
}

/// A weather message's change key: without what moves on by itself (the
/// eased state, the ground, the time, the host's place).
fn weather_key(w: &v1::SessionWeather) -> Vec<u8> {
    fn steady(w: &mut v1::SessionWeather) {
        w.now = None;
        w.session_s = 0.0;
        w.transition_left_s = 0.0;
        w.wetness = 0.0;
        w.puddles = 0.0;
        w.snow_cover = 0.0;
    }
    let mut w = w.clone();
    steady(&mut w);
    w.temperature_at = None;
    for c in &mut w.cells {
        if let Some(cw) = c.weather.as_mut() {
            steady(cw);
        }
    }
    w.encode_to_vec()
}

/// The parts of a compact snapshot for one receiver (spec 6.2.1 T2):
/// `base` with `riders` (the receiver's own first, then by distance from
/// it), one piece when it fits [`MAX_PART_BYTES`], else as many parts as
/// needed, each a valid `Snapshot` of the same tick; the riders farther
/// than [`FAR_M`] only every [`FAR_EVERY`]th snapshot, round-robin.
/// `dist`: each rider's distance from the receiver (m).
pub fn split(
    base: &v1::Snapshot,
    mut riders: Vec<v1::RiderUpdate>,
    dist: impl Fn(&v1::RiderUpdate) -> f64,
) -> Vec<v1::Snapshot> {
    let whole = v1::Snapshot {
        riders: riders.clone(),
        ..base.clone()
    };
    if whole.encoded_len() + WRAPPER_BYTES <= MAX_PART_BYTES {
        return vec![whole];
    }
    let round = base.server_tick / u64::from(ocw_core::TICKS_PER_BROADCAST);
    let mut keyed: Vec<(f64, v1::RiderUpdate)> = riders.drain(..).map(|u| (dist(&u), u)).collect();
    keyed.retain(|(d, u)| *d <= FAR_M || (round + u64::from(u.rider_id)).is_multiple_of(FAR_EVERY));
    keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
    // The session's state (clock, weather, traffic …) goes in the first
    // part only; the others carry the tick and their riders.
    let bare = v1::Snapshot {
        server_tick: base.server_tick,
        human_riders: base.human_riders,
        collisions: base.collisions,
        chaotic_bots: base.chaotic_bots,
        damage: base.damage,
        traffic: base.traffic,
        ..Default::default()
    };
    let mut parts: Vec<v1::Snapshot> = Vec::new();
    let mut cur = v1::Snapshot {
        riders: Vec::new(),
        ..base.clone()
    };
    for (_, u) in keyed {
        // The rider's bytes, its field tag and length, and the part number.
        let len = u.encoded_len() + 3;
        if !cur.riders.is_empty() && cur.encoded_len() + len + WRAPPER_BYTES + 6 > MAX_PART_BYTES {
            parts.push(std::mem::replace(&mut cur, bare.clone()));
        }
        cur.riders.push(u);
    }
    parts.push(cur);
    let n = parts.len() as u32;
    for (i, p) in parts.iter_mut().enumerate() {
        p.part = i as u32;
        p.parts = n;
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(id: u32, d_cm: u32) -> v1::RiderUpdate {
        v1::RiderUpdate {
            rider_id: id,
            distance_cm: d_cm,
            speed_mm_s: 11_111,
            lateral_offset_cm: -120,
            heading_mrad: 3,
            power_w: 250,
            ..Default::default()
        }
    }

    #[test]
    fn a_small_snapshot_goes_in_one_piece() {
        let base = v1::Snapshot {
            server_tick: 100,
            ..Default::default()
        };
        let parts = split(
            &base,
            (1..=10).map(|i| update(i, i * 100)).collect(),
            |_| 0.0,
        );
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].parts, 0, "unsplit: no part numbers");
        assert_eq!(parts[0].riders.len(), 10);
    }

    #[test]
    fn a_large_snapshot_is_split_nearest_first_and_far_riders_take_turns() {
        let base = v1::Snapshot {
            server_tick: 1000,
            ..Default::default()
        };
        // 100 riders: 60 within 500 m, 40 farther.
        let riders: Vec<v1::RiderUpdate> = (1..=100).map(|i| update(i, i * 1000)).collect();
        let dist = |u: &v1::RiderUpdate| f64::from(u.rider_id) * 10.0 - 100.0;
        let mut seen: BTreeMap<u32, u32> = BTreeMap::new();
        for k in 0..10u64 {
            let b = v1::Snapshot {
                server_tick: base.server_tick + k * 5,
                ..base.clone()
            };
            let parts = split(&b, riders.clone(), dist);
            assert!(parts.len() > 1);
            let mut last = f64::NEG_INFINITY;
            for (i, p) in parts.iter().enumerate() {
                assert_eq!(p.part, i as u32);
                assert_eq!(p.parts, parts.len() as u32);
                assert_eq!(p.server_tick, b.server_tick);
                assert!(
                    p.encoded_len() <= MAX_PART_BYTES + 40,
                    "{}",
                    p.encoded_len()
                );
                for u in &p.riders {
                    let d = dist(u);
                    assert!(d >= last, "nearest first");
                    last = d;
                    *seen.entry(u.rider_id).or_default() += 1;
                }
            }
            // Every near rider in every snapshot.
            for i in 1..=60 {
                assert!(
                    parts
                        .iter()
                        .any(|p| p.riders.iter().any(|u| u.rider_id == i))
                );
            }
        }
        // The far ones twice a second (10 snapshots = 1 s).
        for i in 61..=100 {
            assert_eq!(seen[&i], 2, "rider {i}");
        }
    }

    #[test]
    fn infos_go_once_per_change_and_say_when_a_rider_left() {
        let mut c = Compact::default();
        let mut a = update(1, 0);
        a.display_name = "Ada Rider".into();
        let mut b = update(2, 0);
        b.display_name = "Bea Climber".into();
        assert_eq!(c.changed_infos(&[a.clone(), b.clone()]).len(), 2);
        assert!(c.changed_infos(&[a.clone(), b.clone()]).is_empty());
        b.build_hash = 7;
        let ch = c.changed_infos(&[a.clone(), b.clone()]);
        assert_eq!(ch.len(), 1);
        assert_eq!(ch[0].build_hash, 7);
        let ch = c.changed_infos(std::slice::from_ref(&a));
        assert_eq!(ch.len(), 1);
        assert!(ch[0].left && ch[0].rider_id == 2);
    }

    #[test]
    fn redundant_inputs_are_applied_once_in_order_and_acked() {
        let mut c = Compact::default();
        let r = RiderId(3);
        let input = |w| ocw_sim::RiderInput {
            power_w: w,
            ..Default::default()
        };
        let mut last = 0u32;
        let applied = std::cell::RefCell::new(Vec::new());
        let mut apply = |seq: u32, i: ocw_sim::RiderInput| {
            if seq > last {
                last = seq;
                applied.borrow_mut().push((seq, i.power_w));
                true
            } else {
                false
            }
        };
        c.apply_inputs(r, 10, vec![(1, 100, input(100.0))], &mut apply);
        // Samples 2 and 3 lost; 4 carries them.
        c.apply_inputs(
            r,
            30,
            vec![
                (4, 400, input(400.0)),
                (2, 200, input(200.0)),
                (3, 300, input(300.0)),
                (1, 100, input(100.0)),
            ],
            &mut apply,
        );
        assert_eq!(
            *applied.borrow(),
            vec![(1, 100.0), (2, 200.0), (3, 300.0), (4, 400.0)]
        );
        let log = c.input_log(r).unwrap();
        assert_eq!((log.applied, log.missed, log.last_seq), (4, 0, 4));
        // The fastest input's relation: seq 1 came at server tick 10 with
        // client tick 100 (offset 90); seqs 2 – 4 at 30 (offsets 170 –
        // 370): the newest relation that came fastest is 370.
        assert_eq!(c.input_client_tick(r, 35), 405);
        // A real gap: 5 never comes.
        c.apply_inputs(r, 40, vec![(6, 600, input(1.0))], &mut apply);
        assert_eq!(c.input_log(r).unwrap().missed, 1);
    }

    #[test]
    fn the_clock_and_weather_go_once_a_second_and_on_a_change() {
        let mut c = Compact::default();
        let clock = v1::WorldClock {
            world_unix_ms: 1,
            rate: 1.0,
            ..Default::default()
        };
        assert_eq!(c.session_state_due(5, Some(&clock), None), (true, false));
        let later = v1::WorldClock {
            world_unix_ms: 100,
            ..clock
        };
        assert_eq!(c.session_state_due(10, Some(&later), None), (false, false));
        let paused = v1::WorldClock {
            paused: true,
            ..later
        };
        assert_eq!(c.session_state_due(15, Some(&paused), None), (true, false));
        assert_eq!(c.session_state_due(50, Some(&paused), None), (true, true));
    }
}
