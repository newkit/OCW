//! What a bot client reports (one JSON line per process, `OCW-BOT-REPORT`)
//! and the multiplayer test's verdict over the server's statistics and all
//! bot reports (spec §11.4, `ocw-bot verdict`).

use serde::{Deserialize, Serialize};

use ocw_server::stats::ServerReport;

/// The marker in front of a bot process's report on its standard output.
pub const REPORT_MARKER: &str = "OCW-BOT-REPORT ";

/// Close reasons of a normal end: the server's shutdown, or the bot's own.
pub const NORMAL_CLOSE: [&str; 2] = ["server shutting down", "bot finished"];

/// What a client sees when the server's closing message was lost: the
/// server's endpoint answers with a reset, or nothing comes any more.
pub const LOST_CLOSE: [&str; 2] = ["reset by peer", "timed out"];

/// A rider whose last snapshot is this close to the server's last tick
/// (ticks; 5 s) and whose link then broke saw the server's end.
pub const END_SLACK_TICKS: u64 = 5 * ocw_core::SIM_TICK_HZ as u64;

/// Whether a rider's link ended normally: the server's shutdown or the
/// bot's own end, or a lost closing message right at the server's end
/// (`server_ticks`: the ticks the server ran).
pub fn ended_normally(r: &RiderReport, server_ticks: u64) -> bool {
    match &r.closed {
        None => true,
        Some(c) if NORMAL_CLOSE.iter().any(|n| c.contains(n)) => true,
        Some(c) => {
            LOST_CLOSE.iter().any(|n| c.contains(n))
                && r.last_tick + END_SLACK_TICKS >= server_ticks
        }
    }
}

/// A note when the machine was suspended (sleep) during the run: the
/// monotonic clock stopped while the wall clock went on.
pub fn suspend_note(suspended_s: f64) -> Option<String> {
    (suspended_s > 0.5).then(|| {
        format!(
            "the machine was suspended for {suspended_s:.1} s during the run (sleep): \
             snapshots stop and the link may break meanwhile"
        )
    })
}

/// One bot rider's view of the session. Times are seconds since the bot
/// process started.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RiderReport {
    pub name: String,
    pub route_id: String,
    /// `Welcome.physics_model` as sent (0 from a server older than it).
    #[serde(default)]
    pub physics_model: u32,
    pub joined_at_s: Option<f64>,
    /// Why the server (or the bot itself, course mismatch) refused the join.
    pub rejected: Option<String>,
    /// Why and when the link ended.
    pub closed: Option<String>,
    pub closed_at_s: f64,
    pub snapshots: u64,
    pub stale_snapshots: u64,
    /// Snapshots that came in parts (spec 6.2.1 T2), and the further
    /// parts taken; `RiderInfo` messages (T1).
    #[serde(default)]
    pub snapshot_parts: u64,
    #[serde(default)]
    pub rider_infos: u64,
    pub malformed: u64,
    pub last_tick: u64,
    pub first_snapshot_s: Option<f64>,
    pub last_snapshot_s: Option<f64>,
    /// Longest time without a snapshot (after the first).
    pub max_snapshot_gap_s: f64,
    /// Most riders in one snapshot (the bot itself included).
    pub max_riders_seen: u32,
    /// Display names of the other riders seen, and of those that moved.
    pub others_seen: Vec<String>,
    pub others_moving: Vec<String>,
    /// Own distance at the first and the last own snapshot (m).
    pub start_m: Option<f64>,
    pub end_m: f64,
    pub own_first_s: Option<f64>,
    pub max_speed_mps: f64,
    pub samples_sent: u64,
    /// Highest sample sequence number the server reported as applied.
    pub acked_seq: u32,
    pub samples_acked: bool,
    /// Prediction error at reconciliation (after the warm-up), metres.
    pub prediction_samples: u64,
    pub prediction_error_sum_m: f64,
    pub prediction_error_max_m: f64,
    pub rtt_ms_max: f64,
    /// It found the rider it follows (`--follow`) in the session.
    pub following: bool,
    /// Snapshot interval, jitter and age on arrival (spec §14 Phase 10 B3).
    #[serde(default)]
    pub timing: Option<ocw_server::timing::TimingSummary>,
    /// Road traffic (spec 14 Phase 18, 18E T5): the `TrafficUpdate`s and
    /// their bytes, and the most vehicles near the rider at once.
    #[serde(default)]
    pub traffic_updates: u64,
    #[serde(default)]
    pub traffic_bytes: u64,
    #[serde(default)]
    pub traffic_max_vehicles: u32,
    /// The restart (spec 6.1 *Restart on a server*, `--restart-after`):
    /// asked for, done by the server (own `restarts`), where the rider
    /// was and where the server put it, where it first started, why it
    /// was not sent (an older server), the metres ridden before it, and
    /// the other riders seen jumping to the start.
    #[serde(default)]
    pub restart_requested: bool,
    #[serde(default)]
    pub restarts: u32,
    #[serde(default)]
    pub restart_from_m: Option<f64>,
    #[serde(default)]
    pub restart_to_m: Option<f64>,
    #[serde(default)]
    pub first_start_m: Option<f64>,
    #[serde(default)]
    pub restart_unsupported: Option<String>,
    #[serde(default)]
    pub ridden_before_restart_m: f64,
    #[serde(default)]
    pub others_restarted: Vec<String>,
    /// A ride on a streamed world's road network (spec 2.2.1): the own
    /// path's updates from the server, its resets, those naming a road
    /// outside the blocks the bot holds (or not buildable) and the last
    /// such error; the junctions met and the exits chosen off the default
    /// (sent as turn intents).
    #[serde(default)]
    pub free_ride: bool,
    #[serde(default)]
    pub path_updates: u64,
    #[serde(default)]
    pub path_resets: u64,
    #[serde(default)]
    pub path_errors: u64,
    #[serde(default)]
    pub last_path_error: Option<String>,
    #[serde(default)]
    pub junctions: u64,
    #[serde(default)]
    pub turns_chosen: u64,
    /// Reconciliations that moved the own rider by more than
    /// [`crate::rider::JUMP_M`] after the warm-up (a visible jump).
    #[serde(default)]
    pub position_jumps: u64,
    /// What the link carried (application messages and their bytes).
    #[serde(default)]
    pub rx_bytes: u64,
    #[serde(default)]
    pub tx_bytes: u64,
    #[serde(default)]
    pub rx_messages: u64,
    #[serde(default)]
    pub tx_messages: u64,
}

/// What a bot process cost on its machine (the load test plans the
/// riders per machine with it): resident memory now and at most, CPU time
/// (user + system) and its share of one core over the run, and per rider.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProcessCost {
    pub rss_mb: f64,
    pub peak_rss_mb: f64,
    pub cpu_s: f64,
    /// CPU seconds per second of the run (1.0 = one core busy).
    pub cpu_cores: f64,
    pub riders: u32,
    pub rss_mb_per_rider: f64,
    pub cpu_cores_per_rider: f64,
}

impl RiderReport {
    pub fn prediction_error_mean_m(&self) -> f64 {
        self.prediction_error_sum_m / self.prediction_samples.max(1) as f64
    }

    /// Metres ridden between the first and the last own snapshot (before
    /// and after a restart).
    pub fn ridden_m(&self) -> f64 {
        self.ridden_before_restart_m + self.start_m.map_or(0.0, |s| self.end_m - s)
    }
}

/// A restart puts the rider back this close to where it first started (m):
/// the session's start place, in a free formation place.
pub const RESTART_AT_START_M: f64 = 30.0;

impl ProcessCost {
    /// `12.3 MB RSS (peak 14.0), 0.21 cores for 20 riders: 0.62 MB / 0.011 cores per rider`.
    pub fn line(&self) -> String {
        format!(
            "{:.1} MB RSS (peak {:.1}), {:.3} cores ({:.1} s CPU) for {} riders: {:.2} MB / {:.4} cores per rider",
            self.rss_mb,
            self.peak_rss_mb,
            self.cpu_cores,
            self.cpu_s,
            self.riders,
            self.rss_mb_per_rider,
            self.cpu_cores_per_rider
        )
    }
}

/// One bot process (`ocw-bot`): its riders on one machine.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BotReport {
    /// The label given with `--label` (e.g. the OS), never a host name.
    pub label: String,
    pub os: String,
    pub route_id: String,
    pub route_sha256: String,
    pub seconds: f64,
    /// Seconds the machine was suspended (wall clock minus monotonic clock).
    #[serde(default)]
    pub suspended_s: f64,
    pub riders: Vec<RiderReport>,
    /// The process's memory and CPU (absent where it cannot be measured
    /// and from older bots).
    #[serde(default)]
    pub cost: Option<ProcessCost>,
    /// The streamed world the riders rode (absent for a route).
    #[serde(default)]
    pub world: Option<crate::world::WorldStats>,
}

impl BotReport {
    /// The report as one line with the marker, for standard output.
    pub fn to_line(&self) -> String {
        format!(
            "{REPORT_MARKER}{}",
            serde_json::to_string(self).expect("plain data")
        )
    }

    /// Every report in a process's output (lines with the marker).
    pub fn from_output(text: &str) -> Vec<Result<Self, String>> {
        text.lines()
            .filter_map(|l| l.trim_end_matches('\r').split_once(REPORT_MARKER))
            .map(|(_, json)| serde_json::from_str(json).map_err(|e| e.to_string()))
            .collect()
    }
}

/// What the verdict expects.
#[derive(Debug, Clone, PartialEq)]
pub struct Expect {
    /// Bot processes (machines) that were started.
    pub bot_processes: usize,
    /// Riders per process.
    pub riders_per_process: u32,
    /// Display names of the GUI clients that take part (the kiosk, a
    /// headless camera client).
    pub clients: Vec<String>,
    /// Minimum metres every bot rider must ride.
    pub min_ridden_m: f64,
    /// Snapshot rate as a share of 10 Hz over the connected time.
    pub min_snapshot_share: f64,
    pub max_snapshot_gap_s: f64,
    pub max_prediction_error_mean_m: f64,
    pub max_prediction_error_m: f64,
    /// Share of ticks that may start a whole tick late / take longer than a tick.
    pub max_late_share: f64,
    pub max_over_budget_share: f64,
    /// Mean tick work as a share of the 20 ms budget.
    pub max_mean_tick_share: f64,
    /// The session has road traffic: every rider must get vehicles.
    pub traffic: bool,
    /// The session rides a streamed world's road network (free ride): the
    /// riders spread over the roads, so each must see another rider (not
    /// every one); every rider's path must be readable, and the field
    /// must have chosen exits at junctions.
    pub road_network: bool,
}

impl Default for Expect {
    fn default() -> Self {
        Self {
            bot_processes: 1,
            riders_per_process: 1,
            clients: Vec::new(),
            min_ridden_m: 20.0,
            min_snapshot_share: 0.9,
            max_snapshot_gap_s: 1.0,
            max_prediction_error_mean_m: 0.5,
            max_prediction_error_m: ocw_sim::prediction::SNAP_THRESHOLD_M,
            max_late_share: 0.01,
            max_over_budget_share: 0.001,
            max_mean_tick_share: 0.25,
            traffic: false,
            road_network: false,
        }
    }
}

/// One check of the verdict.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

/// The verdict: every check, passed or not.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Verdict {
    pub checks: Vec<Check>,
}

impl Verdict {
    pub fn passed(&self) -> bool {
        !self.checks.is_empty() && self.checks.iter().all(|c| c.ok)
    }

    fn check(&mut self, name: impl Into<String>, ok: bool, detail: impl Into<String>) {
        self.checks.push(Check {
            name: name.into(),
            ok,
            detail: detail.into(),
        });
    }

    /// Human-readable lines: `PASS name: detail` / `FAIL …`, then the result.
    pub fn lines(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .checks
            .iter()
            .map(|c| {
                format!(
                    "{} {}: {}",
                    if c.ok { "PASS" } else { "FAIL" },
                    c.name,
                    c.detail
                )
            })
            .collect();
        let failed = self.checks.iter().filter(|c| !c.ok).count();
        out.push(if self.passed() {
            format!("RESULT: PASS ({} checks)", self.checks.len())
        } else {
            format!(
                "RESULT: FAIL ({failed} of {} checks failed)",
                self.checks.len()
            )
        });
        out
    }
}

/// Checks the server's statistics and the bots' reports against `expect`.
pub fn verdict(server: &ServerReport, bots: &[BotReport], expect: &Expect) -> Verdict {
    let mut v = Verdict::default();
    let riders: Vec<(&BotReport, &RiderReport)> = bots
        .iter()
        .flat_map(|b| b.riders.iter().map(move |r| (b, r)))
        .collect();
    let want_bots = expect.bot_processes * expect.riders_per_process as usize;
    v.check(
        "bot processes reported",
        bots.len() == expect.bot_processes && riders.len() == want_bots,
        format!(
            "{} of {} processes, {} of {want_bots} riders",
            bots.len(),
            expect.bot_processes,
            riders.len()
        ),
    );
    // Server side.
    let mut clients: Vec<String> = riders.iter().map(|(_, r)| r.name.clone()).collect();
    clients.extend(expect.clients.iter().cloned());
    let missing: Vec<&String> = clients
        .iter()
        .filter(|n| !server.joined.contains(n))
        .collect();
    v.check(
        "all clients joined the server",
        missing.is_empty(),
        if missing.is_empty() {
            format!("{} joined", server.joined.len())
        } else {
            format!("missing: {missing:?}")
        },
    );
    v.check(
        "no client left before the end",
        server.left.is_empty(),
        if server.left.is_empty() {
            "none".to_owned()
        } else {
            format!("left early: {:?}", server.left)
        },
    );
    let total = clients.len() + server.bots as usize;
    v.check(
        "all riders in the session at once",
        server.peak_riders >= total,
        format!("peak {} of {total}", server.peak_riders),
    );
    let ticks = server.ticks.max(1) as f64;
    v.check(
        "server ran in real time",
        server.real_time && server.ticks > 0,
        format!("{} ticks, {:.1} s", server.ticks, server.sim_time_s),
    );
    v.check(
        "server tick timing",
        server.mean_tick_us <= expect.max_mean_tick_share * server.budget_us
            && server.over_budget_ticks as f64 <= expect.max_over_budget_share * ticks
            && server.late_ticks as f64 <= expect.max_late_share * ticks,
        format!(
            "mean {:.0} µs, max {:.0} µs (budget {:.0} µs), {} over budget, {} late (max {:.1} ms)",
            server.mean_tick_us,
            server.max_tick_us,
            server.budget_us,
            server.over_budget_ticks,
            server.late_ticks,
            server.max_late_ms
        ),
    );
    // The course: every bot loaded the server's route – or, on a road
    // network (the server's statistics name no route), the same world as
    // the other bots, with the course the server's Welcome named.
    let first_world = bots
        .iter()
        .find_map(|b| b.world.as_ref().map(|w| w.name.clone()));
    let wrong: Vec<String> = bots
        .iter()
        .filter(|b| {
            if expect.road_network {
                return b.world.as_ref().map(|w| &w.name) != first_world.as_ref()
                    || Some(&b.route_id) != bots.first().map(|f| &f.route_id);
            }
            b.route_id != server.route_id
                || (!server.route_sha256.is_empty() && b.route_sha256 != server.route_sha256)
        })
        .map(|b| format!("{} rides {:?}", b.label, b.route_id))
        .collect();
    v.check(
        "same course everywhere",
        wrong.is_empty(),
        if wrong.is_empty() && expect.road_network {
            format!("the road network of {:?}", first_world.unwrap_or_default())
        } else if wrong.is_empty() {
            format!(
                "{:?}{}",
                server.route_id,
                if server.route_sha256.is_empty() {
                    String::new()
                } else {
                    format!(
                        " (sha256 {}…)",
                        &server.route_sha256[..12.min(server.route_sha256.len())]
                    )
                }
            )
        } else {
            wrong.join(", ")
        },
    );
    // The physics model the server named in its Welcomes (spec 5.1); the
    // bots predict with their own build's.
    let mut models: Vec<u32> = riders
        .iter()
        .filter(|(_, r)| r.joined_at_s.is_some())
        .map(|(_, r)| r.physics_model)
        .collect();
    models.sort_unstable();
    models.dedup();
    let ours = ocw_sim::physics::MODEL_VERSION;
    v.check(
        "physics model",
        models.len() <= 1,
        match models[..] {
            [] => "no rider joined".to_owned(),
            [m] => {
                let m = ocw_sim::physics::model_of_wire(m);
                if m == ours {
                    format!("server and bots ride model {m}")
                } else {
                    format!("physics differs: the server rides model {m}, the bots {ours}")
                }
            }
            _ => format!("riders were told different models: {models:?}"),
        },
    );
    // Client side, per rider.
    for (b, r) in &riders {
        let who = format!("{} [{}]", r.name, b.label);
        let mut problems = Vec::new();
        if let Some(why) = &r.rejected {
            problems.push(format!("rejected: {why}"));
        }
        if r.joined_at_s.is_none() {
            problems.push("never joined".to_owned());
        }
        if !ended_normally(r, server.ticks) {
            problems.push(format!(
                "disconnected: {} (last snapshot at tick {} of {})",
                r.closed.as_deref().unwrap_or_default(),
                r.last_tick,
                server.ticks
            ));
        }
        let connected_s = match (r.first_snapshot_s, r.last_snapshot_s) {
            (Some(a), Some(b)) => b - a,
            _ => 0.0,
        };
        let wanted = (connected_s * 10.0 * expect.min_snapshot_share).floor() as u64;
        if r.snapshots == 0 || r.snapshots < wanted {
            problems.push(format!(
                "{} snapshots in {connected_s:.0} s (want ≥ {wanted})",
                r.snapshots
            ));
        }
        if r.max_snapshot_gap_s > expect.max_snapshot_gap_s {
            problems.push(format!("snapshot gap {:.2} s", r.max_snapshot_gap_s));
        }
        let others: Vec<&String> = clients.iter().filter(|n| **n != r.name).collect();
        let unseen: Vec<&&String> = others
            .iter()
            .filter(|n| !r.others_seen.contains(n))
            .collect();
        if expect.road_network {
            if !others.is_empty() && r.others_seen.is_empty() {
                problems.push("saw no other rider".to_owned());
            }
            if !r.free_ride {
                problems.push("did not ride the road network".to_owned());
            }
            if r.path_errors > 0 {
                problems.push(format!(
                    "{} path updates not readable ({})",
                    r.path_errors,
                    r.last_path_error.as_deref().unwrap_or_default()
                ));
            }
        } else if !unseen.is_empty() {
            problems.push(format!("did not see {unseen:?}"));
        }
        let still: Vec<&&String> = others
            .iter()
            .filter(|n| r.others_seen.contains(n) && !r.others_moving.contains(n))
            .collect();
        if !still.is_empty() {
            problems.push(format!("saw {still:?} standing still"));
        }
        if !expect.road_network && (r.max_riders_seen as usize) < total {
            problems.push(format!(
                "at most {} of {total} riders in a snapshot",
                r.max_riders_seen
            ));
        }
        if r.ridden_m() < expect.min_ridden_m {
            problems.push(format!("rode only {:.0} m", r.ridden_m()));
        }
        if !r.samples_acked {
            problems.push("the server applied none of its samples".to_owned());
        }
        if r.prediction_samples == 0 {
            problems.push("no prediction samples".to_owned());
        } else if r.prediction_error_mean_m() > expect.max_prediction_error_mean_m
            || r.prediction_error_max_m > expect.max_prediction_error_m
        {
            problems.push(format!(
                "prediction off: mean {:.2} m, max {:.2} m",
                r.prediction_error_mean_m(),
                r.prediction_error_max_m
            ));
        }
        if expect.traffic && r.traffic_max_vehicles == 0 {
            problems.push(format!(
                "no road vehicles ({} traffic updates)",
                r.traffic_updates
            ));
        }
        let traffic = if r.traffic_updates > 0 {
            let s = (r.closed_at_s - r.joined_at_s.unwrap_or(0.0)).max(1.0);
            format!(
                ", road traffic: {} updates, {:.0} B/s, up to {} vehicles near",
                r.traffic_updates,
                r.traffic_bytes as f64 / s,
                r.traffic_max_vehicles
            )
        } else {
            String::new()
        };
        let detail = format!(
            "{} snapshots ({} stale), max gap {:.2} s, saw {} riders, rode {:.0} m, prediction mean {:.3} m / max {:.2} m, rtt ≤ {:.0} ms{traffic}",
            r.snapshots,
            r.stale_snapshots,
            r.max_snapshot_gap_s,
            r.max_riders_seen,
            r.ridden_m(),
            r.prediction_error_mean_m(),
            r.prediction_error_max_m,
            r.rtt_ms_max
        );
        let detail = match suspend_note(b.suspended_s) {
            Some(n) => format!("{detail}; note: {n}"),
            None => detail,
        };
        v.check(
            format!("rider {who}"),
            problems.is_empty(),
            if problems.is_empty() {
                detail
            } else {
                format!("{}; {detail}", problems.join("; "))
            },
        );
    }
    // The road network (free ride): the field met junctions and chose
    // exits off the default (spec 2.2.1); the jumps the riders saw.
    if expect.road_network {
        let met: u64 = riders.iter().map(|(_, r)| r.junctions).sum();
        let chosen: u64 = riders.iter().map(|(_, r)| r.turns_chosen).sum();
        let jumps: u64 = riders.iter().map(|(_, r)| r.position_jumps).sum();
        v.check(
            "junctions ridden with exit choices",
            met > 0 && chosen > 0,
            format!(
                "{met} junctions met, {chosen} exits chosen off the default, {jumps} position jumps"
            ),
        );
    }
    // What the bot processes cost (the load test's riders per machine).
    for b in bots {
        if let Some(c) = &b.cost {
            v.check(format!("bot process [{}] cost", b.label), true, c.line());
        }
    }
    // Restarts (spec 6.1 *Restart on a server*, `ocw-bot --restart-after`):
    // each asked-for restart put the rider back at the start, and the
    // other bots saw it jump.
    let restarted: Vec<&RiderReport> = riders
        .iter()
        .map(|(_, r)| *r)
        .filter(|r| r.restart_requested)
        .collect();
    if !restarted.is_empty() {
        let mut problems = Vec::new();
        for r in &restarted {
            let gap = r
                .restart_to_m
                .zip(r.first_start_m)
                .map(|(to, first)| (to - first).abs());
            match (r.restarts, gap) {
                (0, _) => problems.push(format!(
                    "{}: not restarted ({})",
                    r.name,
                    r.restart_unsupported.as_deref().unwrap_or("no answer")
                )),
                (_, Some(g)) if g > RESTART_AT_START_M => {
                    problems.push(format!("{}: restarted {g:.0} m from the start", r.name))
                }
                _ => {}
            }
            let watchers = riders
                .iter()
                .filter(|(_, o)| o.name != r.name && o.others_seen.contains(&r.name))
                .count();
            let saw = riders
                .iter()
                .filter(|(_, o)| o.others_restarted.contains(&r.name))
                .count();
            if r.restarts > 0 && saw < watchers {
                problems.push(format!(
                    "{}: {saw} of {watchers} riders saw the jump",
                    r.name
                ));
            }
        }
        v.check(
            "restarts at the start",
            problems.is_empty(),
            if problems.is_empty() {
                restarted
                    .iter()
                    .map(|r| {
                        format!(
                            "{} {:.0} m -> {:.0} m",
                            r.name,
                            r.restart_from_m.unwrap_or_default(),
                            r.restart_to_m.unwrap_or_default()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                problems.join("; ")
            },
        );
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rider(name: &str, others: &[&str]) -> RiderReport {
        RiderReport {
            name: name.into(),
            route_id: "loop".into(),
            joined_at_s: Some(1.0),
            closed: Some("the server closed the connection: server shutting down".into()),
            last_tick: 3100,
            snapshots: 600,
            first_snapshot_s: Some(1.0),
            last_snapshot_s: Some(61.0),
            max_snapshot_gap_s: 0.2,
            max_riders_seen: 3,
            others_seen: others.iter().map(|s| s.to_string()).collect(),
            others_moving: others.iter().map(|s| s.to_string()).collect(),
            start_m: Some(0.0),
            end_m: 400.0,
            samples_sent: 240,
            acked_seq: 238,
            samples_acked: true,
            prediction_samples: 500,
            prediction_error_sum_m: 25.0,
            prediction_error_max_m: 0.4,
            ..Default::default()
        }
    }

    fn setup() -> (ServerReport, Vec<BotReport>, Expect) {
        let server = ServerReport {
            sim_time_s: 62.0,
            ticks: 3100,
            real_time: true,
            mean_tick_us: 300.0,
            max_tick_us: 4000.0,
            budget_us: 20_000.0,
            peak_riders: 3,
            joined: vec!["linux-1".into(), "mac-1".into(), "Kiosk".into()],
            riders_at_end: 3,
            route_id: "loop".into(),
            ..Default::default()
        };
        let bot = |label: &str, r: RiderReport| BotReport {
            label: label.into(),
            os: "linux".into(),
            route_id: "loop".into(),
            riders: vec![r],
            ..Default::default()
        };
        let bots = vec![
            bot("linux", rider("linux-1", &["mac-1", "Kiosk"])),
            bot("macos", rider("mac-1", &["linux-1", "Kiosk"])),
        ];
        let expect = Expect {
            bot_processes: 2,
            riders_per_process: 1,
            clients: vec!["Kiosk".into()],
            ..Default::default()
        };
        (server, bots, expect)
    }

    #[test]
    fn a_good_session_passes() {
        let (server, bots, expect) = setup();
        let v = verdict(&server, &bots, &expect);
        assert!(v.passed(), "{:#?}", v.lines());
        assert!(v.lines().last().unwrap().starts_with("RESULT: PASS"));
    }

    /// `--road-network` (spec 11.4.1 *Bots on road networks*): the server
    /// names no route; the bots rode the same world, each saw another
    /// (not all: they spread), read every path, and the field chose exits.
    #[test]
    fn a_road_network_session() {
        let (mut server, mut bots, mut expect) = setup();
        server.route_id.clear();
        expect.road_network = true;
        expect.clients.clear();
        server.joined.retain(|n| n != "Kiosk");
        server.peak_riders = 2;
        for b in &mut bots {
            b.route_id = "free-ride".into();
            b.world = Some(crate::world::WorldStats {
                name: "Bot town (made up)".into(),
                ..Default::default()
            });
            b.cost = Some(ProcessCost {
                rss_mb: 40.0,
                riders: 1,
                ..Default::default()
            });
            let r = &mut b.riders[0];
            r.route_id = "free-ride".into();
            r.free_ride = true;
            r.junctions = 4;
            r.turns_chosen = 1;
            r.max_riders_seen = 2;
            r.others_seen.retain(|n| n != "Kiosk");
            r.others_moving.retain(|n| n != "Kiosk");
        }
        let v = verdict(&server, &bots, &expect);
        assert!(v.passed(), "{:#?}", v.lines());
        let names: Vec<_> = v.checks.iter().map(|c| c.name.as_str()).collect();
        assert!(names.contains(&"junctions ridden with exit choices"));
        assert!(names.contains(&"bot process [linux] cost"));
        let failing = |f: &dyn Fn(&mut Vec<BotReport>)| {
            let mut b = bots.clone();
            f(&mut b);
            verdict(&server, &b, &expect)
                .checks
                .into_iter()
                .filter(|c| !c.ok)
                .map(|c| c.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            failing(&|b| b[1].riders[0].path_errors = 2),
            ["rider mac-1 [macos]"]
        );
        assert_eq!(
            failing(&|b| b.iter_mut().for_each(|x| x.riders[0].turns_chosen = 0)),
            ["junctions ridden with exit choices"]
        );
        assert_eq!(
            failing(&|b| b[1].world.as_mut().unwrap().name = "Another world".into()),
            ["same course everywhere"]
        );
    }

    #[test]
    fn each_problem_fails_its_check() {
        let failed = |f: &dyn Fn(&mut ServerReport, &mut Vec<BotReport>)| {
            let (mut s, mut b, e) = setup();
            f(&mut s, &mut b);
            let v = verdict(&s, &b, &e);
            assert!(!v.passed());
            v.checks
                .iter()
                .filter(|c| !c.ok)
                .map(|c| c.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            failed(&|s, _| s.joined.retain(|n| n != "Kiosk")),
            ["all clients joined the server"]
        );
        assert_eq!(
            failed(&|s, _| s.left.push("mac-1".into())),
            ["no client left before the end"]
        );
        assert_eq!(failed(&|s, _| s.late_ticks = 100), ["server tick timing"]);
        assert_eq!(
            failed(&|_, b| {
                b.pop();
            }),
            ["bot processes reported"]
        );
        assert_eq!(
            failed(&|_, b| b[1].route_id = "hills".into()),
            ["same course everywhere"]
        );
        let rider_fails = |f: &dyn Fn(&mut RiderReport)| failed(&|_, b| f(&mut b[0].riders[0]));
        let one = vec!["rider linux-1 [linux]".to_owned()];
        assert_eq!(
            rider_fails(&|r| {
                // Lost a minute before the end: a real disconnect.
                r.closed = Some("connection lost: timed out".into());
                r.last_tick = 100;
            }),
            one
        );
        // A reset right at the server's end: its closing message was lost.
        let (s, mut b, e) = setup();
        b[0].riders[0].closed = Some("connection lost: reset by peer".into());
        b[0].riders[0].last_tick = 3000;
        assert!(verdict(&s, &b, &e).passed());
        b[0].riders[0].last_tick = 2000;
        assert!(!verdict(&s, &b, &e).passed());
        assert_eq!(rider_fails(&|r| r.snapshots = 100), one);
        assert_eq!(rider_fails(&|r| r.max_snapshot_gap_s = 3.0), one);
        assert_eq!(
            rider_fails(&|r| r.others_seen.retain(|n| n != "Kiosk")),
            one
        );
        assert_eq!(rider_fails(&|r| r.others_moving.clear()), one);
        assert_eq!(rider_fails(&|r| r.end_m = 5.0), one);
        assert_eq!(rider_fails(&|r| r.samples_acked = false), one);
        assert_eq!(rider_fails(&|r| r.prediction_error_max_m = 9.0), one);
        assert_eq!(
            rider_fails(&|r| r.rejected = Some("world package mismatch".into())),
            one
        );
        assert_eq!(rider_fails(&|r| r.max_riders_seen = 2), one);
    }

    /// Spec 5.1: the verdict names the physics model the server rides and
    /// says so when the bots' build has another.
    #[test]
    fn the_verdict_reports_the_physics_model() {
        let (server, mut bots, expect) = setup();
        let ours = ocw_sim::physics::MODEL_VERSION;
        let line = |model: u32, bots: &mut Vec<BotReport>| {
            for b in bots.iter_mut() {
                b.riders[0].physics_model = model;
            }
            let v = verdict(&server, bots, &expect);
            let c = v.checks.iter().find(|c| c.name == "physics model").unwrap();
            assert!(c.ok);
            c.detail.clone()
        };
        assert_eq!(
            line(ours, &mut bots),
            format!("server and bots ride model {ours}")
        );
        assert!(line(ours + 1, &mut bots).starts_with("physics differs"));
    }

    #[test]
    fn suspends_are_noted() {
        assert!(suspend_note(0.1).is_none());
        assert!(suspend_note(2.4).unwrap().contains("2.4 s"));
        let (s, mut b, e) = setup();
        b[1].suspended_s = 3.0;
        let v = verdict(&s, &b, &e);
        assert!(v.passed());
        assert!(v.lines().iter().any(|l| l.contains("suspended for 3.0 s")));
    }

    #[test]
    fn an_empty_verdict_does_not_pass() {
        assert!(!Verdict::default().passed());
    }

    #[test]
    fn reports_are_found_in_process_output() {
        let (_, bots, _) = setup();
        let out = format!(
            "INFO starting\r\n{}\r\nnoise\n{}\nOCW-BOT-REPORT {{broken\n",
            bots[0].to_line(),
            bots[1].to_line()
        );
        let found = BotReport::from_output(&out);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].as_ref().unwrap(), &bots[0]);
        assert_eq!(found[1].as_ref().unwrap(), &bots[1]);
        assert!(found[2].is_err());
    }
}
