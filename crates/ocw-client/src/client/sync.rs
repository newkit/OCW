//! The protocol half of spec 6.2.1 on the client (N6 – N11): compact and
//! split snapshots with `RiderInfo` (T1 / T2), the old-data limit (T3),
//! redundant samples at a steady 10 Hz with the steering and junction
//! copies (O1 / O5 / P1), the input ack and the replay (O2 / O3), the own
//! rider's visual offset (O4), the late junction choice and the path
//! mismatch blended in the plane (P2 / P3) and restarted riders kept in
//! place while their new path comes (P4).
//!
//! Everything here works with an older server too: without
//! `Welcome.compact_snapshots` the snapshots are full (nothing to merge
//! or fill in), without `Welcome.input_ack` the own rider is reconciled by
//! the snapshot's age as before – and still drawn with the visual offset
//! of O4 instead of a blend of the physics.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ocw_core::RiderId;
use ocw_protocol::v1;
use ocw_sim::RiderState;
use ocw_sim::prediction::{Moved, StepInput};
use ocw_sim::smoothing::{Correction, VisualOffset};

use super::ClientCore;

/// Samples go at least this often (prediction steps: 10 Hz), besides at
/// once on a change (spec 6.2.1 O1).
pub const SAMPLE_EVERY_STEPS: u64 = 5;
/// The earlier inputs each sample repeats (O1: K = 4).
pub const RECENT_INPUTS: usize = 4;
/// The prediction steps whose inputs are kept for the replay (O3: 2 s).
pub const INPUT_HISTORY_STEPS: usize = 100;
/// A snapshot later than this behind the freshest of the last seconds is
/// old data (T3: s): not used for the own rider (the others' buffer drops
/// what is behind its playback anyway).
pub const OLD_SNAPSHOT_S: f64 = 1.0;
/// A server state at most this many steps ahead of the own steps is
/// moved back to them by its speed (see `reconcile_own`).
pub const MAX_AHEAD_STEPS: u64 = 10;
/// How long the input ack's relations are kept for the largest (s).
pub const ACK_WINDOW_S: f64 = 10.0;
/// The relation in use changes only by this many steps or more.
pub const ACK_HYSTERESIS_STEPS: i64 = 2;
/// A path mismatch farther than this between the two roads at the own
/// rider (m) is a snap, else a swerve onto the server's road (P3).
pub const PATH_SWAP_SNAP_M: f64 = 15.0;
/// How long the "missed the turn" notice shows (s).
pub const MISSED_TURN_NOTICE_S: f64 = 4.0;

/// The client's state of spec 6.2.1 N6 – N11.
#[derive(Debug, Default)]
pub(crate) struct NetSync {
    /// The server sends compact snapshots and `RiderInfo` (T1).
    pub compact: bool,
    /// Every rider's name, bike, look and account (T1).
    pub infos: BTreeMap<RiderId, v1::RiderInfo>,
    /// The parts of a split snapshot being merged (T2): the snapshot so
    /// far and the parts in it.
    pub parts: Option<(v1::Snapshot, BTreeSet<u32>)>,
    /// The server acknowledges inputs (O2).
    pub input_ack: bool,
    /// The own rider was reconciled since the Welcome (the first time it
    /// is placed at once: joining is a designed jump, R5).
    pub own_placed: bool,
    /// The input ack's relation (client step minus server tick) of the
    /// snapshots of the last [`ACK_WINDOW_S`], by client time: the
    /// largest is used, so the replay's length does not jump by a step
    /// whenever the fastest sample leaves the server's own window (each
    /// step is ~20 cm at 40 km/h).
    pub ack_offsets: VecDeque<(f64, i64)>,
    /// The relation in use: it moves only when the largest of the window
    /// differs from it by two steps or more (a step's jitter of the
    /// relation does not move the rider by a step, ~20 cm at 40 km/h; a
    /// constant relation one step off only shifts when a power change
    /// shows, by millimetres).
    pub ack_offset: Option<i64>,
    /// Prediction steps since the start: the samples' client tick.
    pub steps: u64,
    /// Each step's inputs of the last 2 s (O3).
    pub inputs: VecDeque<(u64, StepInput)>,
    /// The last inputs sent (repeated in the next samples, O1).
    pub recent: VecDeque<v1::PastInput>,
    /// The step of the last sample.
    pub sample_step: u64,
    /// The newest steering intent, repeated in every sample (O5).
    pub steer_copy: Option<v1::SteerIntent>,
    /// The newest junction choice and its junction's path distance,
    /// repeated until the rider passed it (P1).
    pub turn_copy: Option<(v1::TurnIntent, f64)>,
    /// The own rider's visual offset (O4, P3).
    pub own_offset: VisualOffset,
    /// When the own rider was put on the server's road (P3).
    pub missed_turn_at: Option<f64>,
    /// Restarted riders waiting for their new path (P4): drawn standing
    /// where they were.
    pub held: BTreeMap<RiderId, RiderState>,
    /// Counters for `net.stats`.
    pub stats: SyncStats,
}

/// What [`NetSync`] did (for `net.stats` and the tests).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SyncStats {
    /// `RiderInfo` messages taken.
    pub rider_infos: u64,
    /// Split snapshots merged, and those used with a part missing.
    pub merged: u64,
    pub incomplete: u64,
    /// Snapshots too old for the own rider (T3).
    pub old: u64,
    /// Own reconciliations replayed from the input ack (O3), by age.
    pub replayed: u64,
    pub by_age: u64,
    /// Own corrections drawn as an offset, and snaps (O4).
    pub own_blended: u64,
    pub own_snapped: u64,
    /// Own path swaps blended in the plane, and snapped (P3).
    pub swerves: u64,
    pub path_snaps: u64,
}

impl ClientCore {
    /// A new session (a Welcome): what the server offers, nothing kept.
    pub(super) fn sync_welcome(&mut self, w: &v1::Welcome) {
        let s = &mut self.sync;
        s.compact = w.compact_snapshots;
        s.input_ack = w.input_ack;
        s.infos.clear();
        s.parts = None;
        s.recent.clear();
        s.held.clear();
        s.own_offset.clear();
        s.turn_copy = None;
        s.steer_copy = None;
        s.own_placed = false;
        s.ack_offsets.clear();
        s.ack_offset = None;
    }

    /// A rider's name, bike, look and account, or that it left (T1).
    pub(super) fn on_rider_info(&mut self, info: v1::RiderInfo) {
        self.sync.stats.rider_infos += 1;
        let id = RiderId(info.rider_id);
        if info.left {
            self.sync.infos.remove(&id);
        } else {
            self.sync.infos.insert(id, info);
        }
    }

    /// A snapshot as the server sent it, made whole (T1 / T2): the parts
    /// of a split one merged (`None` while parts are missing; a newer tick
    /// uses an incomplete one first), each compact rider filled in from
    /// its `RiderInfo`. Returns the snapshots to take, in order, with the
    /// riders to keep although they are not in it.
    pub(super) fn whole_snapshots(
        &mut self,
        s: v1::Snapshot,
    ) -> Vec<(v1::Snapshot, BTreeSet<RiderId>)> {
        let mut out = Vec::new();
        if s.parts > 1 {
            match self.sync.parts.take() {
                Some((mut m, mut got)) if m.server_tick == s.server_tick => {
                    if got.insert(s.part) {
                        merge_part(&mut m, s);
                    }
                    if got.len() as u32 >= m.parts {
                        self.sync.stats.merged += 1;
                        out.push(m);
                    } else {
                        self.sync.parts = Some((m, got));
                    }
                }
                older => {
                    // A part of a newer tick: the older one as it is (its
                    // missing riders are guessed, 6.2.1 R3); a part of an
                    // older tick goes on its own (the buffer places it).
                    match older {
                        Some((m, _)) if m.server_tick < s.server_tick => {
                            self.sync.stats.incomplete += 1;
                            out.push(m);
                            self.sync.parts = Some((s.clone(), BTreeSet::from([s.part])));
                        }
                        Some(kept) => {
                            self.sync.parts = Some(kept);
                            out.push(s);
                        }
                        None => {
                            self.sync.parts = Some((s.clone(), BTreeSet::from([s.part])));
                        }
                    }
                }
            }
        } else {
            out.push(s);
        }
        out.into_iter()
            .map(|mut s| {
                let keep = if self.sync.compact {
                    for u in &mut s.riders {
                        // The own Echo rider comes whole.
                        if u.bike_profile.is_empty()
                            && let Some(i) = self.sync.infos.get(&RiderId(u.rider_id))
                        {
                            ocw_protocol::hydrate_update(u, i);
                        }
                    }
                    let here: BTreeSet<u32> = s.riders.iter().map(|u| u.rider_id).collect();
                    self.sync
                        .infos
                        .keys()
                        .filter(|id| !here.contains(&id.0) && Some(**id) != self.rider_id)
                        .copied()
                        .collect()
                } else {
                    BTreeSet::new()
                };
                (s, keep)
            })
            .collect()
    }

    /// The inputs of the prediction step just counted, kept for the
    /// replay (O3).
    pub(super) fn record_input(&mut self, input: StepInput) {
        let s = &mut self.sync;
        s.inputs.push_back((s.steps, input));
        while s.inputs.len() > INPUT_HISTORY_STEPS {
            s.inputs.pop_front();
        }
    }

    /// The inputs of the steps after `tick` up to now, if all are kept.
    fn inputs_since(&self, tick: u64) -> Option<Vec<StepInput>> {
        let s = &self.sync;
        if tick > s.steps {
            return None;
        }
        if tick == s.steps {
            return Some(Vec::new());
        }
        let first = s.inputs.front()?.0;
        if first > tick + 1 {
            return None;
        }
        let v: Vec<StepInput> = s
            .inputs
            .iter()
            .filter(|(t, _)| *t > tick)
            .map(|(_, i)| *i)
            .collect();
        (v.len() as u64 == s.steps - tick).then_some(v)
    }

    /// The extras of a sample (O1 / O2 / O5 / P1): the client tick, the
    /// earlier inputs, the steering and junction copies; and the sample
    /// is kept to be repeated by the next ones.
    pub(super) fn sample_extras(&mut self, sample: &mut v1::SensorSample) {
        let at = self.predictor.state().distance;
        let s = &mut self.sync;
        sample.client_tick = s.steps;
        sample.recent = s.recent.iter().cloned().collect();
        sample.steer = s.steer_copy;
        if s.turn_copy.as_ref().is_some_and(|(_, j)| at > *j) {
            s.turn_copy = None;
        }
        sample.turn = s.turn_copy.as_ref().map(|(t, _)| *t);
        s.recent.push_back(v1::PastInput {
            seq: sample.seq,
            client_tick: s.steps,
            power_w: sample.power_w.unwrap_or(0.0),
            cadence_rpm: sample.cadence_rpm,
            brake: sample.brake.unwrap_or(false),
        });
        while s.recent.len() > RECENT_INPUTS {
            s.recent.pop_front();
        }
        s.sample_step = s.steps;
    }

    /// A sample when none went for 100 ms (O1: samples at a steady 10 Hz,
    /// as well as at once on a change). Call every frame, after the
    /// prediction steps; `None` before the Welcome.
    pub fn heartbeat(&mut self) -> Option<Vec<u8>> {
        self.rider_id?;
        (self.sync.steps >= self.sync.sample_step + SAMPLE_EVERY_STEPS).then(|| self.sample())
    }

    /// Notes the steering intent just sent (repeated in samples, O5).
    pub(super) fn note_steer(&mut self, steer: v1::SteerIntent) {
        self.sync.steer_copy = Some(steer);
    }

    /// Notes the junction choice just sent (P1: repeated in samples until
    /// the junction at path distance `at_m` is passed).
    pub(super) fn note_turn(&mut self, turn: v1::TurnIntent, at_m: f64) {
        self.sync.turn_copy = Some((turn, at_m));
    }

    /// Reconciles the own rider on the road with the server's `state`
    /// (O2 – O4): replayed from the acknowledged step when the server says
    /// it (`input_tick`), else extrapolated by `age_s`; the physics takes
    /// it at once and the difference is drawn as a decaying offset.
    pub(super) fn reconcile_own(
        &mut self,
        state: RiderState,
        input_tick: u64,
        server_tick: u64,
        age_s: f64,
        now_s: f64,
    ) {
        // The relation the server says, held at its largest of the last
        // seconds (see `ack_offsets`).
        let input_tick = if input_tick > 0 {
            let w = &mut self.sync.ack_offsets;
            w.push_back((now_s, input_tick as i64 - server_tick as i64));
            while w.front().is_some_and(|(t, _)| *t < now_s - ACK_WINDOW_S) && w.len() > 1 {
                w.pop_front();
            }
            let hi = w.iter().map(|(_, o)| *o).max().unwrap_or(0);
            let off = match self.sync.ack_offset {
                Some(used) if (hi - used).abs() < ACK_HYSTERESIS_STEPS => used,
                _ => hi,
            };
            self.sync.ack_offset = Some(off);
            (server_tick as i64 + off).max(1) as u64
        } else {
            0
        };
        // The first state after joining: taken as it is (a designed jump).
        if !std::mem::replace(&mut self.sync.own_placed, true) {
            self.predictor.set_state(state);
            self.prev_state = state;
            self.sync.own_offset.clear();
            return;
        }
        let acked = self.sync.input_ack && input_tick > 0;
        // Old data (T3): a state more than a second behind the own steps
        // (a snapshot that waited somewhere) is not taken.
        if acked
            && self.sync.steps.saturating_sub(input_tick) as f64 * ocw_core::SIM_DT > OLD_SNAPSHOT_S
        {
            self.sync.stats.old += 1;
            return;
        }
        // A state of a step the client has not predicted yet (the frame's
        // steps come after its messages; up to a frame at a low frame
        // rate): moved back to the own step by its speed, then taken as
        // it is – never a fallback to the age, which is another clock and
        // moved the rider back and forth by a step.
        let mut state = state;
        let ahead = input_tick.saturating_sub(self.sync.steps);
        let replay = if acked && ahead > 0 && ahead <= MAX_AHEAD_STEPS {
            state.distance -= state.speed * ocw_core::SIM_DT * ahead as f64;
            Some(Vec::new())
        } else {
            acked.then(|| self.inputs_since(input_tick)).flatten()
        };
        let power = self.power_w();
        let track: &dyn ocw_world::Track = match self.free.as_ref().and_then(|f| f.own.as_deref()) {
            Some(p) => p,
            None => &self.route,
        };
        let moved = match replay {
            Some(inputs) => {
                self.sync.stats.replayed += 1;
                self.predictor.reconcile_replay(track, state, &inputs)
            }
            None => {
                self.sync.stats.by_age += 1;
                self.predictor.reconcile_at_once(track, state, age_s, power)
            }
        };

        self.draw_moved(moved, now_s);
    }

    /// The prediction moved by `m` (old minus new): the frame's previous
    /// state moves alike (the frame interpolation shows no step) and the
    /// difference becomes the own visual offset – or, beyond what the cap
    /// removes in a second, a snap (O4).
    pub(super) fn draw_moved(&mut self, m: Moved, now_s: f64) {
        self.prev_state.distance -= m.along;
        self.prev_state.lateral_offset -= m.lateral;
        self.prev_state.heading -= m.heading;
        self.prev_state.speed -= m.speed;
        if m.along.abs() < 1e-6 && m.lateral.abs() < 1e-6 && m.heading.abs() < 1e-7 {
            return;
        }
        let speed = self.predictor.state().speed;
        match self.sync.own_offset.correct_own(
            now_s,
            [m.along, m.lateral, m.heading],
            [m.speed, 0.0, 0.0],
            speed,
        ) {
            Correction::Blended => self.sync.stats.own_blended += 1,
            Correction::Snapped => self.sync.stats.own_snapped += 1,
        }
    }

    /// The own rider's drawn state: the prediction plus its visual offset.
    pub(super) fn own_drawn(&self, state: RiderState, now_s: f64) -> RiderState {
        let (along, lateral, heading) = self.sync.own_offset.at(now_s);
        RiderState {
            distance: state.distance + along,
            lateral_offset: state.lateral_offset + lateral,
            heading: state.heading + heading,
            ..state
        }
    }

    /// The own visual offset now (along, lateral, heading; m, m, rad).
    pub fn own_offset(&self, now_s: f64) -> (f64, f64, f64) {
        self.sync.own_offset.at(now_s)
    }

    /// The own path was replaced by the server's from the rider's place on
    /// (P3: a junction choice too late even with the grace, a route plan's
    /// decision): the difference of the two roads at the rider goes into
    /// the visual offset (the rider swerves onto the server's road like a
    /// late lane change), or – farther than [`PATH_SWAP_SNAP_M`] – a snap.
    pub(super) fn own_path_swapped(
        &mut self,
        old: &ocw_world::RidePath,
        new: &ocw_world::RidePath,
        now_s: f64,
    ) {
        use ocw_world::Track;
        let st = self.predictor.state();
        let a = old.sample(st.distance).offset_position(st.lateral_offset);
        let b = new.sample(st.distance);
        let at = b.offset_position(st.lateral_offset);
        let (dx, dz) = (a[0] - at[0], a[2] - at[2]);
        if dx.hypot(dz) < 0.05 {
            return;
        }
        self.sync.missed_turn_at = Some(now_s);
        if dx.hypot(dz) > PATH_SWAP_SNAP_M {
            self.sync.stats.path_snaps += 1;
            self.sync.own_offset.clear();
            self.prev_state = st;
            return;
        }
        // Along and across the server's road at the rider.
        let (dir, right) = (b.direction, b.right());
        let along = dx * dir[0] + dz * dir[1];
        let lateral = dx * right[0] + dz * right[1];
        self.sync.stats.swerves += 1;
        // A swerve is not limited by the own snap rule (≤ 15 m): blended
        // at the cap.
        let speed = st.speed;
        let cap = ocw_sim::smoothing::own_cap(speed);
        self.sync
            .own_offset
            .along
            .add(now_s, along, ocw_sim::smoothing::OWN_TAU_S, cap);
        self.sync
            .own_offset
            .lateral
            .add(now_s, lateral, 0.5 / 3.0, cap.max(1.0));
    }

    /// The "missed the turn" notice while it shows (P3).
    pub(super) fn missed_turn_notice(&self, now_s: f64) -> Option<String> {
        self.sync
            .missed_turn_at
            .filter(|t| now_s - t < MISSED_TURN_NOTICE_S)
            .map(|_| "missed the turn: the server took the other road".to_owned())
    }

    /// What spec 6.2.1's protocol half did (`net.stats`).
    pub fn sync_stats(&self) -> SyncStats {
        self.sync.stats
    }

    /// The numbers of spec 6.2.1 for `net.stats` and the browser's
    /// `window.ocw.netStats()` (`sync`): the others' playback delay and
    /// its target, how much data is ahead of the playback, the others'
    /// counts (reordered, blended, snapped, stale), the own rider's last
    /// correction and visual offset, the input ack's age and what the
    /// protocol half did.
    pub fn sync_json(&self) -> serde_json::Value {
        let now = self.clock_s;
        let p = self.playback.playback_tick(now);
        let st = &self.stats;
        let (along, lateral, _) = self.sync.own_offset.at(now);
        let s = &self.sync.stats;
        serde_json::json!({
            "compact": self.sync.compact,
            "input_ack": self.sync.input_ack,
            "delay_ms": self.playback.delay_s(now) * 1000.0,
            "target_ms": self.playback.target_s() * 1000.0,
            "ahead_ms": self.others.depth_s(p).map(|d| d * 1000.0),
            "guessed_s": self.others_guessed_s(now),
            "reordered": st.reordered_snapshots,
            "stale": st.stale_snapshots,
            "blended": st.blended,
            "snapped": st.snapped,
            "own_error_m": self.predictor.last_error(),
            "own_offset_m": [along, lateral],
            "input_ack_steps": self.sync.ack_offset.map(|o| self.sync.steps as i64 - (self.stats.last_snapshot_tick as i64 + o)),
            "rider_infos": s.rider_infos,
            "merged": s.merged,
            "incomplete": s.incomplete,
            "old": s.old,
            "replayed": s.replayed,
            "by_age": s.by_age,
            "own_blended": s.own_blended,
            "own_snapped": s.own_snapped,
            "swerves": s.swerves,
            "path_snaps": s.path_snaps,
        })
    }

    /// [`Self::sync_json`] as lines for the console's `net.stats`.
    pub fn sync_report(&self) -> String {
        let v = self.sync_json();
        let f = |k: &str| v[k].as_f64().unwrap_or(0.0);
        let u = |k: &str| v[k].as_u64().unwrap_or(0);
        format!(
            "others: delay {:.0} ms (target {:.0} ms), data ahead {} ms, guessed {:.2} s; {} reordered, {} stale, {} blended, {} snapped\nown: last correction {:.3} m, offset {:+.3} m along {:+.3} m across, {} replayed from the input ack ({} steps ago), {} by age, {} snaps, {} swerves onto the server's road\nprotocol: compact snapshots {}, input ack {}, {} RiderInfo, {} split snapshots merged ({} incomplete), {} old",
            f("delay_ms"),
            f("target_ms"),
            v["ahead_ms"]
                .as_f64()
                .map_or("-".to_owned(), |a| format!("{a:.0}")),
            f("guessed_s"),
            u("reordered"),
            u("stale"),
            u("blended"),
            u("snapped"),
            f("own_error_m").abs(),
            v["own_offset_m"][0].as_f64().unwrap_or(0.0),
            v["own_offset_m"][1].as_f64().unwrap_or(0.0),
            u("replayed"),
            v["input_ack_steps"]
                .as_i64()
                .map_or("-".to_owned(), |a| a.to_string()),
            u("by_age"),
            u("own_snapped"),
            u("swerves"),
            if self.sync.compact {
                "on"
            } else {
                "off (older server)"
            },
            if self.sync.input_ack {
                "on"
            } else {
                "off (older server)"
            },
            u("rider_infos"),
            u("merged"),
            u("incomplete"),
            u("old"),
        )
    }

    /// The prediction steps since the start (the samples' client tick).
    pub fn client_tick(&self) -> u64 {
        self.sync.steps
    }

    /// Whether the server sends compact snapshots / acknowledges inputs.
    pub fn compact_snapshots(&self) -> bool {
        self.sync.compact
    }

    pub fn input_ack(&self) -> bool {
        self.sync.input_ack
    }
}

/// Adds a part's riders (and the session state of the first part) to the
/// snapshot being merged.
fn merge_part(m: &mut v1::Snapshot, p: v1::Snapshot) {
    if m.clock.is_none() {
        m.clock = p.clock;
    }
    if m.weather.is_none() {
        m.weather = p.weather;
    }
    if m.traffic.is_none() {
        m.traffic = p.traffic;
    }
    m.riders.extend(p.riders);
}
