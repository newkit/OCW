//! The protocol half of spec 6.2.1 on the client (N6 – N11): compact and
//! split snapshots with `RiderInfo` (T1 / T2), redundant samples at a steady 10 Hz with the steering and junction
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
/// … and while the link loses (N12: the server missed an input, or
/// [`LOSSY_LINK`] of the snapshots were lost in the last 10 s): K = 8, so
/// a burst of up to 8 lost samples (0.8 s) costs no input.
pub const RECENT_INPUTS_LOSSY: usize = 8;
/// The snapshots' loss from which the samples repeat more (0 – 1).
pub const LOSSY_LINK: f64 = 0.02;
/// How long the longer repeats stay after the last sign of loss
/// (prediction steps: 30 s).
pub const LOSSY_HOLD_STEPS: u64 = 1500;
/// Time the frame clock dropped (a long frame: Bevy's virtual clock
/// advances at most 0.25 s a frame) is caught up by at most this many
/// prediction steps at once (2 s); the rest only moves the step counter
/// and the next own state is taken as it is (see
/// [`ClientCore::catch_up`]).
pub const MAX_CATCH_UP_STEPS: u64 = 100;
/// The prediction steps whose inputs are kept for the replay (O3: 2 s).
pub const INPUT_HISTORY_STEPS: usize = 100;
/// A server state at most this many steps ahead of the own steps is
/// moved back to them by its speed, one farther is taken as it is (see
/// `reconcile_own`).
pub const MAX_AHEAD_STEPS: u64 = 25;
/// The relation in use changes only by this many steps or more.
pub const ACK_HYSTERESIS_STEPS: i64 = 2;
/// A path mismatch farther than this between the two roads at the own
/// rider (m) is a snap, else a swerve onto the server's road (P3).
pub const PATH_SWAP_SNAP_M: f64 = 15.0;
/// How long the "your turn reached the server too late" notice shows (s).
pub const MISSED_TURN_NOTICE_S: f64 = 4.0;
/// A path change at the own rider is put down to a junction at most this
/// far before or behind the rider (m; the rounded corner starts at most
/// 10 m before a junction, the path may reach the client a second late).
pub const SWAP_JUNCTION_M: f64 = 60.0;
/// The junctions whose last sent choice is kept (to tell a refused
/// choice from a default exit, spec 6.2.1 P3).
pub const SENT_TURNS_KEPT: usize = 4;

/// What an own path change at the rider was (spec 6.2.1 P3, decision of
/// 2026-12-21): only a choice the server did not take is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PathSwap {
    /// The client sent a choice for the junction and the server's path
    /// takes another exit there: the notice says which.
    ChoiceNotTaken { took: String },
    /// No choice sent for the junction: the server took its exit (the
    /// default), nothing to tell.
    DefaultExit,
    /// No junction's exit changed (the server locked first with the same
    /// exit, a route's way back, a path the server built otherwise).
    Other,
}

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
    /// The input ack's relation in use (client step minus server tick):
    /// it moves only when the server's differs from it by two steps or
    /// more (a step's jitter of the relation does not move the rider by a
    /// step, ~20 cm at 40 km/h; a constant relation a step off only shows
    /// when the power changes, by millimetres).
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
    /// The notice of a choice the server did not take and when (P3).
    pub missed_turn: Option<(String, f64)>,
    /// The last choice sent for each of the last junctions (`None`: "no
    /// choice", taking one back), newest last.
    pub sent_turns: VecDeque<(ocw_world::graph::VertexId, Option<ocw_sim::TurnChoice>)>,
    /// Restarted riders waiting for their new path (P4): drawn standing
    /// where they were.
    pub held: BTreeMap<RiderId, RiderState>,
    /// Counters for `net.stats`.
    pub stats: SyncStats,
    /// The network as the rider sees it (N12: the overlay, the relay
    /// runs).
    pub meter: crate::netmeter::NetMeter,
    /// Dropped frame time not yet caught up (s, under a step).
    pub catch_up_s: f64,
    /// The samples repeat [`RECENT_INPUTS_LOSSY`] inputs until this step.
    pub lossy_until: u64,
    /// All frame time dropped and caught up since the start (s).
    pub dropped_total_s: f64,
    /// The last own state retaken: how many steps ahead of the own steps
    /// (negative: behind) and when (for `net_json`).
    pub last_retake: Option<(i64, f64)>,
}

/// What [`NetSync`] did (for `net.stats` and the tests).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SyncStats {
    /// `RiderInfo` messages taken.
    pub rider_infos: u64,
    /// Split snapshots merged, and those used with a part missing.
    pub merged: u64,
    pub incomplete: u64,
    /// Own reconciliations replayed from the input ack (O3), by age.
    pub replayed: u64,
    pub by_age: u64,
    /// Own corrections drawn as an offset, and snaps (O4).
    pub own_blended: u64,
    pub own_snapped: u64,
    /// Own states taken as they are because they lay far from the own
    /// steps (the client did not predict for a while).
    pub retaken: u64,
    /// Own path swaps blended in the plane, and snapped (P3).
    pub swerves: u64,
    pub path_snaps: u64,
    /// Own path changes at the rider by what they were (P3, 2026-12-21):
    /// a choice the server did not take (told), a junction without a
    /// choice (the default exit), neither; and new paths (wild mode's
    /// turn round, joining a road from the terrain, a restart, a
    /// teleport).
    pub turns_not_taken: u64,
    pub default_exits: u64,
    pub other_swaps: u64,
    pub path_resets: u64,
    /// Prediction steps run to catch up time the frame clock dropped (a
    /// long frame), and steps only counted beyond [`MAX_CATCH_UP_STEPS`].
    pub caught_up: u64,
    pub skipped: u64,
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
        s.sent_turns.clear();
        s.steer_copy = None;
        s.own_placed = false;
        s.ack_offset = None;
        s.meter.new_session();
        s.meter
            .set_rate_hz(f64::from(w.broadcast_rate_hz.max(1)).min(50.0));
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
        // More repeats while the link loses (N12).
        let keep = if s.steps < s.lossy_until {
            RECENT_INPUTS_LOSSY
        } else {
            RECENT_INPUTS
        };
        while s.recent.len() > keep {
            s.recent.pop_front();
        }
        s.sample_step = s.steps;
    }

    /// The own rider's update (N12): the newest seq the server applied
    /// and the inputs it never got; a new miss, or a lossy link, makes the
    /// samples repeat [`RECENT_INPUTS_LOSSY`] inputs for
    /// [`LOSSY_HOLD_STEPS`].
    pub(super) fn note_own_inputs(&mut self, last_seq: u32, missed: u32) {
        let s = &mut self.sync;
        let more = missed > s.meter.inputs_missed;
        s.meter.on_own_update(last_seq, missed);
        let w = s.meter.window();
        if more || (w.snapshots >= 20 && w.loss >= LOSSY_LINK) {
            s.lossy_until = s.steps + LOSSY_HOLD_STEPS;
        }
    }

    /// How many earlier inputs the samples repeat now (O1, N12).
    pub fn repeated_inputs(&self) -> usize {
        if self.sync.steps < self.sync.lossy_until {
            RECENT_INPUTS_LOSSY
        } else {
            RECENT_INPUTS
        }
    }

    /// Catches up `dropped_s` of time the app's frame clock dropped (a
    /// frame longer than the clock's largest step – Bevy's virtual time
    /// advances at most 0.25 s a frame – while the server rode on: a
    /// world or tiles loading, the page in the background). The
    /// prediction runs the missing steps with the inputs it has (at most
    /// [`MAX_CATCH_UP_STEPS`]; beyond that the steps are only counted and
    /// the next own state is taken as it is, a designed jump), so the
    /// samples' client tick keeps its relation to the server's clock.
    /// Without it the input ack said a step far ahead of the own steps for
    /// the 2 s the server keeps the fastest relation, and every own state
    /// was taken as it is (the browser's start, v8.12: 24 states retaken,
    /// a snap, up to 41 m/s of drawn speed change in a frame; N12).
    /// Returns the steps run. Only for a server on its own clock (remote,
    /// or the desktop's threaded local server), never for one stepped by
    /// the same frames.
    pub fn catch_up(&mut self, dropped_s: f64) -> u64 {
        if dropped_s.is_nan() || dropped_s <= 0.0 {
            return 0;
        }
        // The others' playback and the network measure take the client's
        // clock as it is: from now on it means a server time `dropped_s`
        // later (else every long frame grew the others' delay, to 0.8 s
        // in the browser's start over the relay).
        self.playback.shift_clock(dropped_s);
        self.sync.meter.shift_clock(dropped_s);
        self.sync.dropped_total_s += dropped_s;
        let s = &mut self.sync;
        s.catch_up_s += dropped_s;
        let steps = (s.catch_up_s / ocw_core::SIM_DT + 1e-9).floor();
        s.catch_up_s = (s.catch_up_s - steps * ocw_core::SIM_DT).max(0.0);
        let steps = steps as u64;
        let run = steps.min(MAX_CATCH_UP_STEPS);
        for _ in 0..run {
            self.predict_step();
        }
        let skip = steps - run;
        if skip > 0 {
            for _ in 0..skip {
                self.arrival.step();
            }
            self.sync.steps += skip;
            self.clock_s += skip as f64 * ocw_core::SIM_DT;
            // The history has a gap: the next own state is taken as it is
            // (a designed jump after a stall of seconds).
            self.sync.inputs.clear();
            self.sync.own_placed = false;
        }
        self.sync.stats.caught_up += run;
        self.sync.stats.skipped += skip;
        run
    }

    /// One drawn frame into the network measure (N12): the others' drawn
    /// distance and speed, the playback delay, the longest guess. Both
    /// apps call it with the frame's riders (`RideView.riders`).
    pub fn net_frame(&mut self, now_s: f64, riders: &[ocw_render::RiderView]) {
        let own = self.rider_id;
        let others: Vec<_> = riders
            .iter()
            .filter(|r| Some(r.id) != own && !r.is_local)
            .map(|r| (r.id, r.state.distance, r.state.speed))
            .collect();
        let delay = self.playback.delay_s(now_s);
        let guessed = self.others_guessed_s(now_s);
        self.sync.meter.frame(now_s, &others, delay, guessed);
    }

    /// The client's clock (s): the game time of the newest snapshot read,
    /// moved on by every prediction step since (for numbers asked for
    /// without a time, e.g. `window.ocw.netStats()`).
    pub fn clock_s(&self) -> f64 {
        self.clock_s
    }

    /// All frame time the app's clock dropped and [`Self::catch_up`] took
    /// (s): the game time plus this is the wall clock's time since the
    /// start (the browser's motion measure takes its frames on it).
    pub fn dropped_total_s(&self) -> f64 {
        self.sync.dropped_total_s
    }

    /// The network measure (N12).
    pub fn net_meter(&self) -> &crate::netmeter::NetMeter {
        &self.sync.meter
    }

    /// The network's numbers as JSON (N12: `net.stats json`,
    /// `window.ocw.netStats().net`, read by the relay runs' verdict).
    pub fn net_json(&self, now_s: f64) -> serde_json::Value {
        let m = &self.sync.meter;
        let w = m.window();
        let rtt = self.snapshot_age_s * 2.0;
        serde_json::json!({
            "rtt_ms": (rtt > 0.0).then_some(rtt * 1000.0),
            "loss": w.loss,
            "jitter_ms": w.jitter_ms,
            "snapshot_age_ms": m.snapshot_age_s(now_s).map(|a| a * 1000.0),
            "snapshots": m.snapshots,
            "delay_ms": self.playback.delay_s(now_s) * 1000.0,
            "delay_max_ms": m.delay_max_ms,
            "frames": m.frames,
            "counted_s": m.counted_s(),
            "max_jump_m": m.max_jump_m,
            "p99_jump_m": m.p99_jump_m(),
            "p99_speed_dev_pct": m.p99_speed_dev_pct(),
            "stop_frames": m.stop_frames,
            "longest_stop_s": m.longest_stop_s,
            "guessed_s": self.others_guessed_s(now_s),
            "guessed_max_s": m.guessed_max_s,
            "others_snapped": self.stats.snapped,
            "others_blended": self.stats.blended,
            "corrections": m.corrections,
            "large_corrections": m.large_corrections,
            "max_correction_m": m.max_correction_m,
            "last_correction_m": m.last_correction_m,
            "own_snapped": self.sync.stats.own_snapped,
            "retaken": self.sync.stats.retaken,
            "last_retake": self.sync.last_retake.map(|(steps, at)| serde_json::json!({"steps_ahead": steps, "at_s": at})),
            "max_jump_at_s": m.max_jump_at_s,
            "delay_max_at_s": m.delay_max_at_s,
            "dropped_s": self.sync.dropped_total_s,
            "caught_up": self.sync.stats.caught_up,
            "skipped": self.sync.stats.skipped,
            "inputs_applied": m.inputs_applied,
            "inputs_missed": m.inputs_missed,
            "repeated_inputs": self.repeated_inputs(),
            "input_ack": self.sync.input_ack,
        })
    }

    /// The overlay's four lines (N12, `net.overlay`).
    pub fn net_overlay_text(&self, now_s: f64) -> String {
        let m = &self.sync.meter;
        let w = m.window();
        let rtt = self.snapshot_age_s * 2.0;
        let ms = |v: Option<f64>| v.map_or("-".to_owned(), |v| format!("{v:.0}"));
        format!(
            "net  rtt {} ms  jitter {:.0} ms  loss {:.1} %  snapshot age {} ms\nothers  delay {:.0} ms (target {:.0})  guessed {:.2} s  jump max {:.2} m  stops {}\nown  correction {:.1} cm (max {:.1}, > 25 cm: {})  snaps {}\ninputs  applied #{}  missed {}  repeated {}{}",
            ms((rtt > 0.0).then_some(rtt * 1000.0)),
            w.jitter_ms,
            w.loss * 100.0,
            ms(m.snapshot_age_s(now_s).map(|a| a * 1000.0)),
            self.playback.delay_s(now_s) * 1000.0,
            self.playback.target_s() * 1000.0,
            self.others_guessed_s(now_s),
            m.max_jump_m,
            m.stop_frames,
            m.last_correction_m * 100.0,
            m.max_correction_m * 100.0,
            m.large_corrections,
            self.sync.stats.own_snapped,
            m.inputs_applied,
            m.inputs_missed,
            self.repeated_inputs(),
            if self.sync.input_ack {
                ""
            } else {
                "  (no input ack: an older server)"
            },
        )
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

    /// A choice sent for `junction` (kept to judge a later path change).
    pub(super) fn note_sent_turn(
        &mut self,
        junction: ocw_world::graph::VertexId,
        choice: Option<ocw_sim::TurnChoice>,
    ) {
        let sent = &mut self.sync.sent_turns;
        sent.retain(|(v, _)| *v != junction);
        sent.push_back((junction, choice));
        while sent.len() > SENT_TURNS_KEPT {
            sent.pop_front();
        }
    }

    /// What the change from `old` to `new` at the rider (path distance
    /// `d`) was: the junction near the rider, met the same way on both
    /// paths, whose exit differs (or that only `new` locked) – with a
    /// choice sent for it that `new` does not take, a choice not taken.
    pub(super) fn path_swap(
        &self,
        old: &ocw_world::RidePath,
        new: &ocw_world::RidePath,
        d: f64,
    ) -> PathSwap {
        let old_locked = old.junctions_locked();
        let exit_of =
            |j: &ocw_world::network::Junction, i: usize| (j.exits[i].edge, j.exits[i].forward);
        for (j, at, taken, arrival) in new.junctions_locked() {
            if (at - d).abs() > SWAP_JUNCTION_M {
                continue;
            }
            let took = exit_of(&j, taken);
            // The old path at the same junction met the same way (a
            // turned-round path meets it otherwise): the exit it locked,
            // or none (it ended there: the server locked first).
            let before = match old_locked
                .iter()
                .filter(|(oj, _, _, a)| oj.vertex == j.vertex && *a == arrival)
                .min_by(|x, y| (x.1 - at).abs().total_cmp(&(y.1 - at).abs()))
            {
                Some((oj, _, i, _)) => Some(exit_of(oj, *i)),
                None if old.end_vertex() == Some(j.vertex) && old.arrival() == Some(arrival) => {
                    None
                }
                None => continue,
            };
            if before == Some(took) {
                continue;
            }
            let sent = self
                .sync
                .sent_turns
                .iter()
                .find(|(v, _)| *v == j.vertex)
                .and_then(|(_, c)| *c);
            return match sent {
                Some(c) if (c.edge, c.forward) == took => PathSwap::Other,
                Some(_) => PathSwap::ChoiceNotTaken {
                    took: took_name(new.network(), &j, taken),
                },
                None => PathSwap::DefaultExit,
            };
        }
        PathSwap::Other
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
        // The relation the server says (it is already the fastest of its
        // last 2 s), moved only by two steps or more: its jitter of a step
        // does not move the rider by a step (~20 cm at 40 km/h), a real
        // change (a slower path, steps the client did not take while a
        // world loaded) is taken at once.
        let input_tick = if input_tick > 0 {
            let said = input_tick as i64 - server_tick as i64;
            let off = match self.sync.ack_offset {
                // After a drop the first inputs that reach the server may
                // be seconds old (they waited in QUIC's buffer), and the
                // server takes the relation from them: not a slower
                // network, the one before the drop holds.
                Some(used) if used > said && self.recovering(now_s) => used,
                Some(used) if (said - used).abs() < ACK_HYSTERESIS_STEPS => used,
                _ => said,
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
        // A state of a step the client has not predicted yet (the frame's
        // steps come after its messages; up to a frame at a low frame
        // rate): moved back to the own step by its speed, then taken as
        // it is – never a fallback to the age, which is another clock and
        // moved the rider back and forth by a step.
        let mut state = state;
        let ahead = input_tick.saturating_sub(self.sync.steps);
        let behind = self.sync.steps.saturating_sub(input_tick);
        if acked && (ahead > MAX_AHEAD_STEPS || behind as usize > INPUT_HISTORY_STEPS) {
            // Far from the own steps (the client did not predict for a
            // while, e.g. while its world loaded): taken as it is, a
            // designed jump – never the age's clock in between, which
            // differs by the way up and moved the rider back and forth.
            self.predictor.set_state(state);
            self.prev_state = state;
            self.sync.own_offset.clear();
            self.sync.stats.retaken += 1;
            self.sync.last_retake = Some((ahead as i64 - behind as i64, now_s));
            return;
        }
        let replay = if acked && ahead > 0 {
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
        self.sync.meter.on_correction(m.along.hypot(m.lateral));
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
        // Told only when the server did not take the rider's choice (the
        // decision of 2026-12-21); the swerve or snap is the same for all.
        match self.path_swap(old, new, st.distance) {
            PathSwap::ChoiceNotTaken { took } => {
                self.sync.stats.turns_not_taken += 1;
                self.steer_log.event(
                    "junction",
                    format!("choice not taken: the server's path took {took}"),
                );
                self.sync.missed_turn = Some((
                    format!("Your turn reached the server too late \u{2013} it took {took}"),
                    now_s,
                ));
            }
            PathSwap::DefaultExit => self.sync.stats.default_exits += 1,
            PathSwap::Other => self.sync.stats.other_swaps += 1,
        }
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

    /// The notice of a choice the server did not take while it shows
    /// (P3).
    pub(super) fn missed_turn_notice(&self, now_s: f64) -> Option<String> {
        self.sync
            .missed_turn
            .as_ref()
            .filter(|(_, t)| now_s - t < MISSED_TURN_NOTICE_S)
            .map(|(n, _)| n.clone())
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
            "replayed": s.replayed,
            "by_age": s.by_age,
            "own_blended": s.own_blended,
            "own_snapped": s.own_snapped,
            "retaken": s.retaken,
            "swerves": s.swerves,
            "path_snaps": s.path_snaps,
            "turns_not_taken": s.turns_not_taken,
            "default_exits": s.default_exits,
            "other_swaps": s.other_swaps,
            "path_resets": s.path_resets,
        })
    }

    /// [`Self::sync_json`] as lines for the console's `net.stats`.
    pub fn sync_report(&self) -> String {
        let v = self.sync_json();
        let f = |k: &str| v[k].as_f64().unwrap_or(0.0);
        let u = |k: &str| v[k].as_u64().unwrap_or(0);
        format!(
            "others: delay {:.0} ms (target {:.0} ms), data ahead {} ms, guessed {:.2} s; {} reordered, {} stale, {} blended, {} snapped\nown: last correction {:.3} m, offset {:+.3} m along {:+.3} m across, {} replayed from the input ack ({} steps ago), {} by age, {} snaps, {} swerves onto the server's road\npath changes: {} choices not taken, {} default exits, {} others, {} new paths\nprotocol: compact snapshots {}, input ack {}, {} RiderInfo, {} split snapshots merged ({} incomplete)",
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
            u("turns_not_taken"),
            u("default_exits"),
            u("other_swaps"),
            u("path_resets"),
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

/// The exit `i` of junction `j` for the notice: the road's name, else
/// "straight on" or the road to the left / right.
fn took_name(net: &ocw_world::RoadNetwork, j: &ocw_world::network::Junction, i: usize) -> String {
    let e = &j.exits[i];
    if let Some(name) = net.edge(e.edge).name.as_ref().filter(|n| !n.is_empty()) {
        return name.clone();
    }
    if e.angle_deg.abs() <= ocw_world::network::STRAIGHT_DEG {
        "straight on".to_owned()
    } else if e.angle_deg > 0.0 {
        "the road to the right".to_owned()
    } else {
        "the road to the left".to_owned()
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
