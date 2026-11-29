//! The trainer/sensor protocol as a pure state machine ("sans-IO").
//!
//! Input: the characteristics a device offers, notification values, app
//! commands and clock ticks. Output: [`DeviceEvent`]s for the app and the
//! bytes to write to the FTMS control point. The async runner only moves
//! bytes between this and the Bluetooth stack, so all decisions are testable
//! without hardware.
//!
//! Rules:
//! - Power: FTMS Indoor Bike Data once it has reported power, otherwise the
//!   Cycling Power Service.
//! - Cadence: FTMS cadence if present, otherwise crank revolutions (Cycling
//!   Power or CSC).
//! - Heart rate: Heart Rate Service, otherwise the FTMS heart-rate field.
//! - Control (FTMS): the first SIM/ERG command requests control; once granted
//!   the trainer is started and the latest command is sent. Unanswered
//!   control requests are retried, then given up. A trainer that says
//!   "control not permitted" (0x05) is asked for control again (at most
//!   once per [`CONTROL_TIMEOUT`]) and gets the latest target after it.
//! - One control-point procedure at a time (FTMS and Wahoo, spec 3.4
//!   *Trainer control writes*): the next write goes out only after the
//!   trainer answered the previous one (its response indication), the
//!   write failed, or [`WRITE_TIMEOUT`] passed after the write completed.
//!   Meanwhile targets coalesce – the newest target replaces a queued one
//!   (FTMS: any target, it sets the mode; Wahoo: the same request) –
//!   while control requests (Request Control, Reset, Start, Unlock) keep
//!   their order and are never dropped. Targets go out at most every
//!   [`MIN_TARGET_INTERVAL`]; a target equal to the one just taken is not
//!   written again within [`REPEAT_WINDOW`]. A write refused as busy
//!   ("In Progress", "GATT operation already in progress") is retried once
//!   after [`BUSY_BACKOFF`] (with the newest value by then).
//! - Control (Wahoo, trainers without FTMS): unlock once, then SIM mode
//!   parameters (mass, crr, cw; again after ERG or when they change) and the
//!   gradient, or the ERG target.

use std::time::Duration;

use crate::gatt::cadence::{CadenceCalculator, CrankData};
use crate::gatt::ftms::{self, ControlRequest, ControlResponse, Features, IndoorBikeData};
use crate::gatt::{csc, cycling_power, heart_rate, uuids, wahoo};
use crate::{DeviceCommand, DeviceEvent};

/// How long a written control request may stay unanswered (from the end of
/// its write) before the next one is sent.
pub const WRITE_TIMEOUT: Duration = Duration::from_millis(1500);
/// Pause before the one retry of a write refused as busy.
pub const BUSY_BACKOFF: Duration = Duration::from_millis(250);
/// Least time between two target writes (at most 4 per second).
pub const MIN_TARGET_INTERVAL: Duration = Duration::from_millis(250);
/// A target equal to the last one the trainer took is not sent again
/// within this time (the client's keep-alive comes every 5 s).
pub const REPEAT_WINDOW: Duration = Duration::from_secs(2);
/// How long to wait for the answer to a control request before retrying.
pub const CONTROL_TIMEOUT: Duration = Duration::from_secs(3);
/// Control requests sent before giving up.
pub const CONTROL_ATTEMPTS: u32 = 3;

/// What the protocol wants done.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Output {
    pub events: Vec<DeviceEvent>,
    /// Values to write to the FTMS control point, in order.
    pub control_writes: Vec<Vec<u8>>,
    /// Problems worth logging (malformed data, refused requests).
    pub warnings: Vec<String>,
}

impl Output {
    fn warn(&mut self, msg: impl Into<String>) {
        self.warnings.push(msg.into());
    }
}

/// State of trainer control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlState {
    /// The device has no FTMS control point.
    Unavailable,
    /// Not requested yet.
    Idle,
    /// Control requested at `since`; `attempt` requests sent so far.
    Requested {
        since: Duration,
        attempt: u32,
    },
    Granted,
    /// The trainer refused or never answered.
    Refused,
}

/// State of the Wahoo control path.
#[derive(Debug, Clone, Default)]
struct WahooState {
    unlocked: bool,
    /// SIM mode parameters last sent (mass, crr, cw); `None` = not in SIM mode.
    sim: Option<(f64, f64, f64)>,
    wind_mps: f64,
}

pub struct TrainerProtocol {
    available: Vec<u16>,
    features: Option<Features>,
    control: ControlState,
    /// Latest SIM/ERG command not yet sent (waiting for control).
    pending: Option<DeviceCommand>,
    /// Op code of the last request sent, awaiting its response.
    awaiting: Option<u8>,
    ftms_reports_power: bool,
    ftms_reports_cadence: bool,
    cadence: CadenceCalculator,
    crank_cadence: Option<f64>,
    /// Set when the trainer is controlled through Wahoo's control point.
    wahoo: Option<WahooState>,
    /// Control writes waiting to be sent: trainers handle one control
    /// procedure at a time (a second write before the answer fails).
    queue: std::collections::VecDeque<Queued>,
    /// The write being written or awaiting its answer.
    in_flight: Option<InFlight>,
    /// Nothing is sent before this (the pause before a busy retry).
    hold_until: Option<Duration>,
    /// When the last target write went out (the rate limit).
    last_target_at: Vec<(u8, Duration)>,
    /// The last target the trainer took, and when.
    last_taken: Option<(Vec<u8>, Duration)>,
    /// The latest SIM/ERG command (sent again after control comes back).
    last_command: Option<DeviceCommand>,
    /// When control was last asked for again after a 0x05.
    last_regain: Option<Duration>,
    /// After a lost control: no new control request before this.
    regain_at: Option<Duration>,
}

/// A control write waiting to be sent.
#[derive(Debug, Clone)]
struct Queued {
    bytes: Vec<u8>,
    /// Already refused once as busy.
    retried: bool,
}

/// The control write in progress.
#[derive(Debug, Clone)]
struct InFlight {
    bytes: Vec<u8>,
    retried: bool,
    /// When it was sent (while writing), then the write's completion.
    since: Duration,
}

/// Whether a write error means "busy, try again" (BlueZ "In Progress",
/// Web Bluetooth "GATT operation already in progress", an ATT busy).
pub fn is_busy(e: &crate::DeviceError) -> bool {
    let text = e.to_string().to_ascii_lowercase();
    text.contains("in progress") || text.contains("busy")
}

/// The coalescing class of a control write's op code (`None`: a control
/// request – never dropped, kept in order). FTMS: every target shares one
/// class, a newer one sets the mode anew; Wahoo: one class per request.
fn target_class(wahoo: bool, op: u8) -> Option<u8> {
    if wahoo {
        matches!(
            op,
            wahoo::op::SET_ERG
                | wahoo::op::SET_SIM_MODE
                | wahoo::op::SET_GRADE
                | wahoo::op::SET_WIND_SPEED
        )
        .then_some(op)
    } else {
        matches!(
            op,
            ftms::op::SET_TARGET_INCLINATION
                | ftms::op::SET_TARGET_RESISTANCE
                | ftms::op::SET_TARGET_POWER
                | ftms::op::SET_INDOOR_BIKE_SIMULATION
        )
        .then_some(ftms::op::SET_INDOOR_BIKE_SIMULATION)
    }
}

impl TrainerProtocol {
    /// `available`: the SIG characteristic numbers the device offers;
    /// `features`: the parsed Fitness Machine Feature, if readable.
    pub fn new(available: &[u16], features: Option<Features>) -> Self {
        let ftms = available.contains(&uuids::FITNESS_MACHINE_CONTROL_POINT);
        // FTMS is preferred; Wahoo's own control point only without it.
        let wahoo =
            (!ftms && available.contains(&uuids::WAHOO_TRAINER_CONTROL)).then(WahooState::default);
        let control = if ftms {
            ControlState::Idle
        } else if wahoo.is_some() {
            ControlState::Granted
        } else {
            ControlState::Unavailable
        };
        Self {
            available: available.to_vec(),
            features,
            control,
            pending: None,
            awaiting: None,
            ftms_reports_power: false,
            ftms_reports_cadence: false,
            cadence: CadenceCalculator::default(),
            crank_cadence: None,
            wahoo,
            queue: Default::default(),
            in_flight: None,
            hold_until: None,
            last_target_at: Vec::new(),
            last_taken: None,
            last_command: None,
            last_regain: None,
            regain_at: None,
        }
    }

    pub fn control_state(&self) -> ControlState {
        self.control
    }

    /// Characteristics to subscribe to (notifications or indications).
    pub fn subscriptions(&self) -> Vec<u16> {
        [
            uuids::INDOOR_BIKE_DATA,
            uuids::CYCLING_POWER_MEASUREMENT,
            uuids::CSC_MEASUREMENT,
            uuids::HEART_RATE_MEASUREMENT,
            uuids::FITNESS_MACHINE_CONTROL_POINT,
            uuids::WAHOO_TRAINER_CONTROL,
        ]
        .into_iter()
        .filter(|c| self.available.contains(c))
        .collect()
    }

    fn class(&self, op: u8) -> Option<u8> {
        target_class(self.wahoo.is_some(), op)
    }

    /// Queues a new control write: a target replaces the queued one of its
    /// class and goes to the end (it is the newest); a target equal to the
    /// one in flight or just taken is dropped when nothing else waits.
    fn enqueue(&mut self, w: Vec<u8>, now: Duration) {
        let Some(class) = self.class(w[0]) else {
            self.queue.push_back(Queued {
                bytes: w,
                retried: false,
            });
            return;
        };
        if self.queue.is_empty() {
            let in_flight = self.in_flight.as_ref().is_some_and(|f| f.bytes == w);
            let taken = self
                .last_taken
                .as_ref()
                .is_some_and(|(b, at)| *b == w && now.saturating_sub(*at) < REPEAT_WINDOW);
            if in_flight || taken {
                return;
            }
        }
        let wahoo = self.wahoo.is_some();
        self.queue
            .retain(|q| target_class(wahoo, q.bytes[0]) != Some(class));
        self.queue.push_back(Queued {
            bytes: w,
            retried: false,
        });
    }

    /// Moves new control writes into the queue and releases the next one
    /// when nothing is in flight (see the module rules).
    fn flush(&mut self, out: &mut Output, now: Duration) {
        for w in std::mem::take(&mut out.control_writes) {
            if !w.is_empty() {
                self.enqueue(w, now);
            }
        }
        if let Some(f) = &self.in_flight
            && now.saturating_sub(f.since) >= WRITE_TIMEOUT
        {
            out.warn(format!(
                "control request 0x{:02x} not answered within {} ms; sending the next",
                f.bytes[0],
                WRITE_TIMEOUT.as_millis()
            ));
            self.in_flight = None;
        }
        if self.in_flight.is_some() || self.hold_until.is_some_and(|t| now < t) {
            return;
        }
        self.hold_until = None;
        let Some(front) = self.queue.front() else {
            return;
        };
        let class = self.class(front.bytes[0]);
        if let Some(c) = class
            && !front.retried
            && self
                .last_target_at
                .iter()
                .any(|&(k, t)| k == c && now.saturating_sub(t) < MIN_TARGET_INTERVAL)
        {
            return; // the rate limit: a tick sends it
        }
        let q = self.queue.pop_front().expect("front exists");
        if let Some(c) = class {
            self.last_target_at.retain(|&(k, _)| k != c);
            self.last_target_at.push((c, now));
        }
        out.control_writes.push(q.bytes.clone());
        self.in_flight = Some(InFlight {
            bytes: q.bytes,
            retried: q.retried,
            since: now,
        });
    }

    /// The trainer answered request `op_code` (`ok`: with success).
    fn answered(&mut self, op_code: u8, ok: bool, now: Duration) {
        if let Some(f) = self.in_flight.take_if(|f| f.bytes[0] == op_code)
            && ok
            && self.class(op_code).is_some()
        {
            self.last_taken = Some((f.bytes, now));
        }
    }

    /// The write of `value` (the one in the last `Output::control_writes`)
    /// completed at `now`. `Ok`: its answer is awaited from now on; busy:
    /// retried once after [`BUSY_BACKOFF`] (a newer target of its class
    /// replaces it meanwhile); another error: given up, the next one goes.
    pub fn on_write_result(
        &mut self,
        value: &[u8],
        result: Result<(), &crate::DeviceError>,
        now: Duration,
    ) -> Output {
        let mut out = Output::default();
        if self.in_flight.as_ref().is_some_and(|f| f.bytes == value) {
            match result {
                Ok(()) => {
                    if let Some(f) = self.in_flight.as_mut() {
                        f.since = now;
                    }
                }
                Err(e) => {
                    let f = self.in_flight.take().expect("checked above");
                    if is_busy(e) && !f.retried {
                        self.queue.push_front(Queued {
                            bytes: f.bytes,
                            retried: true,
                        });
                        self.hold_until = Some(now + BUSY_BACKOFF);
                    } else {
                        out.warn(format!(
                            "control point write 0x{:02x} failed{}: {e}",
                            f.bytes[0],
                            if f.retried { " again" } else { "" }
                        ));
                    }
                }
            }
        }
        self.flush(&mut out, now);
        out
    }

    /// The characteristic that `Output::control_writes` go to.
    pub fn control_characteristic(&self) -> u16 {
        if self.wahoo.is_some() {
            uuids::WAHOO_TRAINER_CONTROL
        } else {
            uuids::FITNESS_MACHINE_CONTROL_POINT
        }
    }

    pub fn describe(&self) -> &'static str {
        if self.wahoo.is_some() {
            "smart trainer (Wahoo control)"
        } else if self.control != ControlState::Unavailable {
            "smart trainer (FTMS)"
        } else if self.available.contains(&uuids::INDOOR_BIKE_DATA) {
            "trainer (FTMS, read-only)"
        } else if self.available.contains(&uuids::CYCLING_POWER_MEASUREMENT) {
            "power meter"
        } else if self.available.contains(&uuids::HEART_RATE_MEASUREMENT) {
            "heart-rate sensor"
        } else if self.available.contains(&uuids::CSC_MEASUREMENT) {
            "speed/cadence sensor"
        } else {
            "unsupported device"
        }
    }

    fn has(&self, characteristic: u16) -> bool {
        self.available.contains(&characteristic)
    }

    /// A notification or indication arrived at time `now`.
    pub fn on_notification(&mut self, characteristic: u16, value: &[u8], now: Duration) -> Output {
        let mut out = Output::default();
        match characteristic {
            uuids::INDOOR_BIKE_DATA => match IndoorBikeData::parse(value) {
                Ok(d) => {
                    if let Some(rpm) = d.cadence_rpm {
                        self.ftms_reports_cadence = true;
                        self.crank_cadence = Some(rpm);
                    }
                    if let Some(w) = d.power_w {
                        self.ftms_reports_power = true;
                        out.events.push(DeviceEvent::Power {
                            watts: f64::from(w.max(0)),
                            cadence_rpm: self.cadence_now(now),
                            timestamp: now,
                        });
                    }
                    if let (Some(bpm), false) =
                        (d.heart_rate_bpm, self.has(uuids::HEART_RATE_MEASUREMENT))
                    {
                        out.events.push(DeviceEvent::HeartRate {
                            bpm: f64::from(bpm),
                            timestamp: now,
                        });
                    }
                }
                Err(e) => out.warn(format!("indoor bike data: {e}")),
            },
            uuids::CYCLING_POWER_MEASUREMENT => match cycling_power::Measurement::parse(value) {
                Ok(m) => {
                    if let Some(crank) = m.crank {
                        self.feed_crank(crank, now);
                    }
                    if !self.ftms_reports_power {
                        out.events.push(DeviceEvent::Power {
                            watts: f64::from(m.power_w.max(0)),
                            cadence_rpm: self.cadence_now(now),
                            timestamp: now,
                        });
                    }
                }
                Err(e) => out.warn(format!("cycling power measurement: {e}")),
            },
            uuids::CSC_MEASUREMENT => match csc::Measurement::parse(value) {
                Ok(m) => {
                    if let Some(crank) = m.crank {
                        self.feed_crank(crank, now);
                    }
                }
                Err(e) => out.warn(format!("CSC measurement: {e}")),
            },
            uuids::HEART_RATE_MEASUREMENT => match heart_rate::Measurement::parse(value) {
                Ok(m) => out.events.push(DeviceEvent::HeartRate {
                    bpm: f64::from(m.bpm),
                    timestamp: now,
                }),
                Err(e) => out.warn(format!("heart rate measurement: {e}")),
            },
            uuids::WAHOO_TRAINER_CONTROL => match wahoo::Response::parse(value) {
                Ok(r) => {
                    self.answered(r.op_code, r.is_ok(), now);
                    if !r.is_ok() {
                        out.warn(format!(
                            "Wahoo trainer rejected request 0x{:02x} (result {})",
                            r.op_code, r.result
                        ));
                    }
                }
                Err(e) => out.warn(format!("Wahoo control point: {e}")),
            },
            uuids::FITNESS_MACHINE_CONTROL_POINT => match ControlResponse::parse(value) {
                Ok(r) => self.on_control_response(&r, &mut out, now),
                Err(e) => out.warn(format!("control point: {e}")),
            },
            _ => {}
        }
        self.flush(&mut out, now);
        out
    }

    fn feed_crank(&mut self, crank: CrankData, now: Duration) {
        if !self.ftms_reports_cadence {
            self.crank_cadence = self.cadence.update(crank, now);
        }
    }

    fn cadence_now(&mut self, now: Duration) -> Option<f64> {
        if self.ftms_reports_cadence {
            self.crank_cadence
        } else {
            self.cadence.current(now).or(self.crank_cadence)
        }
    }

    fn on_control_response(&mut self, r: &ControlResponse, out: &mut Output, now: Duration) {
        self.answered(r.request_op_code, r.is_success(), now);
        if self.awaiting == Some(r.request_op_code) {
            self.awaiting = None;
        }
        if r.request_op_code == ftms::op::REQUEST_CONTROL {
            if !matches!(self.control, ControlState::Requested { .. }) {
                return; // a late answer to a repeated request
            }
            if r.is_success() {
                self.control = ControlState::Granted;
                self.send(ControlRequest::StartOrResume, out);
                if let Some(cmd) = self.pending.take() {
                    self.send_command(cmd, out);
                }
            } else {
                self.control = ControlState::Refused;
                self.pending = None;
                out.warn(format!("trainer refused control: {:?}", r.result));
            }
        } else if !r.is_success() {
            out.warn(format!(
                "trainer rejected request 0x{:02x}: {:?}",
                r.request_op_code, r.result
            ));
            if r.result == ftms::ResultCode::ControlNotPermitted
                && self.control == ControlState::Granted
            {
                // The trainer lost our control (another app took it, or
                // it reset): queued targets are stale. Ask again and send
                // the latest target after the grant – at most once per
                // CONTROL_TIMEOUT, else at the tick after it.
                self.queue.clear();
                self.in_flight = None;
                self.hold_until = None;
                self.last_taken = None;
                self.control = ControlState::Idle;
                self.pending = self.last_command;
                let next = self.last_regain.map(|t| t + CONTROL_TIMEOUT);
                if next.is_none_or(|t| now >= t) {
                    self.request_control_again(out, now);
                } else {
                    self.regain_at = next;
                }
            }
        }
    }

    /// Asks for control again after the trainer lost it; the pending
    /// target follows the grant.
    fn request_control_again(&mut self, out: &mut Output, now: Duration) {
        self.regain_at = None;
        if self.pending.is_none() {
            return; // nothing to send: the next command asks
        }
        self.last_regain = Some(now);
        out.warn("trainer lost control (control not permitted): requesting it again");
        self.control = ControlState::Requested {
            since: now,
            attempt: 1,
        };
        self.send(ControlRequest::RequestControl, out);
    }

    fn send(&mut self, req: ControlRequest, out: &mut Output) {
        self.awaiting = Some(req.op_code());
        out.control_writes.push(req.encode());
    }

    /// Whether this trainer simulates wind (spec §14 Phase 9, Q5): Wahoo
    /// control and FTMS trainers with the Indoor Bike Simulation
    /// parameters (or unknown features, which are tried as such); an FTMS
    /// trainer with only an inclination target gets the wind folded into
    /// the gradient ([`SimulationParameters::load`]).
    pub fn takes_wind(&self) -> bool {
        self.wahoo.is_some() || self.features.is_none_or(|f| f.supports_simulation())
    }

    fn send_command(&mut self, cmd: DeviceCommand, out: &mut Output) {
        match cmd {
            DeviceCommand::SetSimulation(p) if self.takes_wind() => self.send(
                ControlRequest::SetSimulation {
                    wind_speed_mps: p.wind_speed_mps,
                    grade: p.grade,
                    crr: p.crr,
                    cw_kg_per_m: p.cw_kg_per_m,
                },
                out,
            ),
            DeviceCommand::SetSimulation(p) => {
                self.send(ControlRequest::SetTargetInclination(p.load(false).0), out)
            }
            DeviceCommand::SetTargetPower(w) => self.send(ControlRequest::SetTargetPower(w), out),
            _ => {}
        }
    }

    /// An app command (SIM / ERG target).
    pub fn on_command(&mut self, cmd: DeviceCommand, now: Duration) -> Output {
        let mut out = Output::default();
        if let Some(w) = self.wahoo.as_mut() {
            wahoo_command(w, cmd, &mut out);
            self.flush(&mut out, now);
            return out;
        }
        let supported = match (cmd, self.features) {
            (DeviceCommand::SetSimulation(_), Some(f)) => {
                f.supports_simulation() || f.supports_inclination_target()
            }
            (DeviceCommand::SetTargetPower(_), Some(f)) => f.supports_power_target(),
            (DeviceCommand::SetSimulation(_) | DeviceCommand::SetTargetPower(_), None) => true,
            _ => return out, // not a trainer command
        };
        if !supported {
            out.warn(format!("trainer does not support {cmd:?}"));
            return out;
        }
        self.last_command = Some(cmd);
        match self.control {
            ControlState::Unavailable => out.warn("device has no FTMS control point"),
            ControlState::Refused => out.warn("trainer refused control; command dropped"),
            ControlState::Granted => self.send_command(cmd, &mut out),
            ControlState::Requested { .. } => self.pending = Some(cmd),
            // Control was just lost: the request waits for the tick.
            ControlState::Idle if self.regain_at.is_some_and(|t| now < t) => {
                self.pending = Some(cmd)
            }
            ControlState::Idle => {
                self.regain_at = None;
                self.pending = Some(cmd);
                self.control = ControlState::Requested {
                    since: now,
                    attempt: 1,
                };
                self.send(ControlRequest::RequestControl, &mut out);
            }
        }
        self.flush(&mut out, now);
        out
    }

    /// Periodic tick: retries unanswered control requests, asks for lost
    /// control again, releases held and rate-limited writes.
    pub fn on_tick(&mut self, now: Duration) -> Output {
        let mut out = Output::default();
        if self.control == ControlState::Idle && self.regain_at.is_some_and(|t| now >= t) {
            self.request_control_again(&mut out, now);
        }
        if let ControlState::Requested { since, attempt } = self.control
            && now.saturating_sub(since) >= CONTROL_TIMEOUT
        {
            if attempt >= CONTROL_ATTEMPTS {
                self.control = ControlState::Refused;
                self.pending = None;
                out.warn("trainer did not answer the control request");
            } else {
                self.control = ControlState::Requested {
                    since: now,
                    attempt: attempt + 1,
                };
                self.send(ControlRequest::RequestControl, &mut out);
            }
        }
        self.flush(&mut out, now);
        out
    }
}

/// Wahoo control path: unlock once, SIM mode when needed, then the target.
fn wahoo_command(w: &mut WahooState, cmd: DeviceCommand, out: &mut Output) {
    let mut send = |r: wahoo::Request| out.control_writes.push(r.encode());
    if !matches!(
        cmd,
        DeviceCommand::SetSimulation(_) | DeviceCommand::SetTargetPower(_)
    ) {
        return;
    }
    if !w.unlocked {
        send(wahoo::Request::Unlock);
        w.unlocked = true;
    }
    match cmd {
        DeviceCommand::SetSimulation(p) => {
            let params = (p.mass_kg, p.crr, p.cw_kg_per_m);
            if w.sim != Some(params) {
                send(wahoo::Request::SimMode {
                    mass_kg: p.mass_kg,
                    crr: p.crr,
                    cw_kg_per_m: p.cw_kg_per_m,
                });
                w.sim = Some(params);
            }
            if p.wind_speed_mps != w.wind_mps {
                send(wahoo::Request::WindSpeed(p.wind_speed_mps));
                w.wind_mps = p.wind_speed_mps;
            }
            send(wahoo::Request::Grade(p.grade));
        }
        DeviceCommand::SetTargetPower(watts) => {
            send(wahoo::Request::Erg(watts));
            w.sim = None; // leaving SIM: send the SIM parameters again later
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SimulationParameters;

    const TRAINER: [u16; 4] = [
        uuids::FITNESS_MACHINE_FEATURE,
        uuids::INDOOR_BIKE_DATA,
        uuids::FITNESS_MACHINE_CONTROL_POINT,
        uuids::CYCLING_POWER_MEASUREMENT,
    ];

    fn s(secs: f64) -> Duration {
        Duration::from_secs_f64(secs)
    }

    fn sim(grade: f64) -> DeviceCommand {
        DeviceCommand::SetSimulation(SimulationParameters {
            grade,
            wind_speed_mps: 0.0,
            crr: 0.004,
            cw_kg_per_m: 0.51,
            mass_kg: 83.0,
            wind_grade: grade,
        })
    }

    fn ok(op: u8) -> [u8; 3] {
        [0x80, op, 0x01]
    }

    #[test]
    fn subscribes_only_to_offered_characteristics() {
        let p = TrainerProtocol::new(&TRAINER, None);
        assert_eq!(
            p.subscriptions(),
            vec![
                uuids::INDOOR_BIKE_DATA,
                uuids::CYCLING_POWER_MEASUREMENT,
                uuids::FITNESS_MACHINE_CONTROL_POINT
            ]
        );
        assert_eq!(p.describe(), "smart trainer (FTMS)");
        let hr = TrainerProtocol::new(&[uuids::HEART_RATE_MEASUREMENT], None);
        assert_eq!(hr.subscriptions(), vec![uuids::HEART_RATE_MEASUREMENT]);
        assert_eq!(hr.describe(), "heart-rate sensor");
        assert_eq!(hr.control_state(), ControlState::Unavailable);
    }

    #[test]
    fn ftms_power_and_cadence_become_events() {
        let mut p = TrainerProtocol::new(&TRAINER, None);
        let out = p.on_notification(
            uuids::INDOOR_BIKE_DATA,
            &[0x44, 0x02, 0xAD, 0x0C, 0xB4, 0x00, 0xFA, 0x00, 0x8E],
            s(1.0),
        );
        assert_eq!(
            out.events,
            vec![
                DeviceEvent::Power {
                    watts: 250.0,
                    cadence_rpm: Some(90.0),
                    timestamp: s(1.0)
                },
                DeviceEvent::HeartRate {
                    bpm: 142.0,
                    timestamp: s(1.0)
                }
            ]
        );
        // Once FTMS reports power, the Cycling Power Service is not used for power.
        let out = p.on_notification(
            uuids::CYCLING_POWER_MEASUREMENT,
            &[0, 0, 0x2C, 0x01],
            s(1.1),
        );
        assert!(out.events.is_empty());
    }

    #[test]
    fn power_meter_with_crank_cadence() {
        let mut p = TrainerProtocol::new(&[uuids::CYCLING_POWER_MEASUREMENT], None);
        // First crank sample: power without cadence.
        let out = p.on_notification(
            uuids::CYCLING_POWER_MEASUREMENT,
            &[0x20, 0x00, 0xC8, 0x00, 0x0A, 0x00, 0x00, 0x04],
            s(0.0),
        );
        assert_eq!(
            out.events,
            vec![DeviceEvent::Power {
                watts: 200.0,
                cadence_rpm: None,
                timestamp: s(0.0)
            }]
        );
        // +2 revolutions in 1 s → 120 rpm.
        let out = p.on_notification(
            uuids::CYCLING_POWER_MEASUREMENT,
            &[0x20, 0x00, 0xC8, 0x00, 0x0C, 0x00, 0x00, 0x08],
            s(1.0),
        );
        assert!(matches!(
            out.events[0],
            DeviceEvent::Power {
                cadence_rpm: Some(c),
                ..
            } if (c - 120.0).abs() < 1e-9
        ));
    }

    #[test]
    fn negative_power_is_reported_as_zero_and_garbage_warns() {
        let mut p = TrainerProtocol::new(&[uuids::CYCLING_POWER_MEASUREMENT], None);
        let out = p.on_notification(
            uuids::CYCLING_POWER_MEASUREMENT,
            &[0, 0, 0x18, 0xFC],
            s(0.0),
        );
        assert!(matches!(out.events[0], DeviceEvent::Power { watts, .. } if watts == 0.0));
        let out = p.on_notification(uuids::CYCLING_POWER_MEASUREMENT, &[0x20], s(0.1));
        assert!(out.events.is_empty());
        assert_eq!(out.warnings.len(), 1);
    }

    #[test]
    fn first_command_requests_control_then_starts_and_sends() {
        let mut p = TrainerProtocol::new(&TRAINER, None);
        let out = p.on_command(sim(0.02), s(0.0));
        assert_eq!(out.control_writes, vec![vec![ftms::op::REQUEST_CONTROL]]);
        // A newer command while waiting replaces the pending one.
        assert!(p.on_command(sim(0.03), s(0.5)).control_writes.is_empty());
        let out = p.on_notification(uuids::FITNESS_MACHINE_CONTROL_POINT, &ok(0x00), s(0.6));
        assert_eq!(p.control_state(), ControlState::Granted);
        // One procedure at a time: start first, the SIM target after its answer.
        assert_eq!(out.control_writes, vec![vec![ftms::op::START_OR_RESUME]]);
        let out = p.on_notification(uuids::FITNESS_MACHINE_CONTROL_POINT, &ok(0x07), s(0.7));
        assert_eq!(
            out.control_writes,
            vec![vec![0x11, 0x00, 0x00, 0x2C, 0x01, 0x28, 0x33]] // 3 %
        );
        // Still waiting for the SIM answer: ERG is queued, sent after it.
        assert!(
            p.on_command(DeviceCommand::SetTargetPower(200.0), s(1.0))
                .control_writes
                .is_empty()
        );
        let out = p.on_notification(uuids::FITNESS_MACHINE_CONTROL_POINT, &ok(0x11), s(1.1));
        assert_eq!(out.control_writes, vec![vec![0x05, 0xC8, 0x00]]);
    }

    #[test]
    fn unanswered_control_requests_are_retried_then_given_up() {
        let mut p = TrainerProtocol::new(&TRAINER, None);
        p.on_command(sim(0.02), s(0.0));
        assert!(p.on_tick(s(2.9)).control_writes.is_empty());
        assert_eq!(p.on_tick(s(3.0)).control_writes, vec![vec![0x00]]);
        assert_eq!(p.on_tick(s(6.0)).control_writes, vec![vec![0x00]]);
        let out = p.on_tick(s(9.0));
        assert!(out.control_writes.is_empty());
        assert_eq!(p.control_state(), ControlState::Refused);
        assert!(!out.warnings.is_empty());
        // Further commands are dropped with a warning.
        let out = p.on_command(sim(0.01), s(10.0));
        assert!(out.control_writes.is_empty() && !out.warnings.is_empty());
    }

    #[test]
    fn refused_control_and_lost_control() {
        let mut p = TrainerProtocol::new(&TRAINER, None);
        p.on_command(sim(0.02), s(0.0));
        let out = p.on_notification(
            uuids::FITNESS_MACHINE_CONTROL_POINT,
            &[0x80, 0x00, 0x05],
            s(0.1),
        );
        assert_eq!(p.control_state(), ControlState::Refused);
        assert!(out.control_writes.is_empty());

        let mut p = TrainerProtocol::new(&TRAINER, None);
        p.on_command(sim(0.02), s(0.0));
        p.on_notification(uuids::FITNESS_MACHINE_CONTROL_POINT, &ok(0x00), s(0.1));
        p.on_notification(uuids::FITNESS_MACHINE_CONTROL_POINT, &ok(0x07), s(0.2));
        // Another app took over: control is requested again at once.
        let out = p.on_notification(
            uuids::FITNESS_MACHINE_CONTROL_POINT,
            &[0x80, 0x11, 0x05],
            s(1.0),
        );
        assert_eq!(out.control_writes, vec![vec![0x00]]);
        assert!(matches!(p.control_state(), ControlState::Requested { .. }));
        // A newer target waits for the grant, then follows the start.
        assert!(p.on_command(sim(0.01), s(1.2)).control_writes.is_empty());
        let cp = uuids::FITNESS_MACHINE_CONTROL_POINT;
        assert_eq!(
            p.on_notification(cp, &ok(0x00), s(1.3)).control_writes,
            vec![vec![0x07]]
        );
        assert_eq!(
            p.on_notification(cp, &ok(0x07), s(1.4)).control_writes,
            vec![vec![0x11, 0x00, 0x00, 0x64, 0x00, 0x28, 0x33]] // 1 %
        );
    }

    /// Control lost again soon after it came back: the next request waits
    /// for CONTROL_TIMEOUT (no request storm against another app), then
    /// goes out on a tick with the latest target pending.
    #[test]
    fn control_lost_twice_waits_before_asking_again() {
        let cp = uuids::FITNESS_MACHINE_CONTROL_POINT;
        let mut p = TrainerProtocol::new(&TRAINER, None);
        p.on_command(sim(0.02), s(0.0));
        p.on_notification(cp, &ok(0x00), s(0.1));
        p.on_notification(cp, &ok(0x07), s(0.2));
        p.on_notification(cp, &[0x80, 0x11, 0x05], s(0.5)); // asks again
        p.on_notification(cp, &ok(0x00), s(0.6));
        p.on_notification(cp, &ok(0x07), s(0.7));
        p.on_notification(cp, &[0x80, 0x11, 0x05], s(1.0));
        assert_eq!(p.control_state(), ControlState::Idle);
        assert!(p.on_command(sim(0.04), s(1.5)).control_writes.is_empty());
        assert!(p.on_tick(s(3.4)).control_writes.is_empty());
        assert_eq!(p.on_tick(s(3.5)).control_writes, vec![vec![0x00]]);
        p.on_notification(cp, &ok(0x00), s(3.6));
        let out = p.on_notification(cp, &ok(0x07), s(3.7));
        assert_eq!(out.control_writes[0][0], 0x11);
        assert_eq!(&out.control_writes[0][3..5], &[0x90, 0x01]); // 4 %
    }

    /// Slow trainer: while one write waits for its answer nothing else
    /// goes out; targets coalesce to the newest, control requests keep
    /// their order.
    #[test]
    fn one_write_in_flight_newest_target_wins_controls_keep_order() {
        let cp = uuids::FITNESS_MACHINE_CONTROL_POINT;
        let mut p = TrainerProtocol::new(&TRAINER, None);
        assert_eq!(
            p.on_command(sim(0.01), s(0.0)).control_writes,
            vec![vec![0x00]]
        );
        p.on_write_result(&[0x00], Ok(()), s(0.05));
        p.on_notification(cp, &ok(0x00), s(0.1)); // start in flight
        p.on_write_result(&[0x07], Ok(()), s(0.15));
        // Four more gradients while the start is unanswered.
        for (i, g) in [0.02, 0.03, 0.04, 0.05].iter().enumerate() {
            let out = p.on_command(sim(*g), s(0.2 + 0.1 * i as f64));
            assert!(out.control_writes.is_empty());
        }
        assert!(p.on_tick(s(0.9)).control_writes.is_empty());
        let out = p.on_notification(cp, &ok(0x07), s(1.0));
        // Only the newest (5 %), not 1–4 %.
        assert_eq!(out.control_writes.len(), 1);
        assert_eq!(&out.control_writes[0][3..5], &[0xF4, 0x01]);
    }

    /// A write refused as busy is retried once after the backoff – with
    /// the newest target by then – and dropped after a second refusal.
    #[test]
    fn busy_write_is_retried_once_with_the_newest_value() {
        let cp = uuids::FITNESS_MACHINE_CONTROL_POINT;
        let busy = crate::DeviceError::Bluetooth("In Progress".into());
        let mut p = TrainerProtocol::new(&TRAINER, None);
        p.on_command(sim(0.01), s(0.0));
        p.on_notification(cp, &ok(0x00), s(0.1));
        let out = p.on_notification(cp, &ok(0x07), s(0.2));
        let first = out.control_writes[0].clone();
        let out = p.on_write_result(&first, Err(&busy), s(0.25));
        assert!(out.control_writes.is_empty() && out.warnings.is_empty());
        // A newer gradient during the backoff replaces the retried one.
        assert!(p.on_command(sim(0.02), s(0.3)).control_writes.is_empty());
        assert!(p.on_tick(s(0.4)).control_writes.is_empty());
        let out = p.on_tick(s(0.5));
        assert_eq!(&out.control_writes[0][3..5], &[0xC8, 0x00]); // 2 %
        // Busy twice for the same value: the retry, then given up.
        let w = out.control_writes[0].clone();
        p.on_write_result(&w, Err(&busy), s(0.55));
        let retry = p.on_tick(s(0.8)).control_writes;
        assert_eq!(retry, vec![w.clone()]);
        let out = p.on_write_result(&w, Err(&busy), s(0.85));
        assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
        assert!(p.on_tick(s(1.0)).control_writes.is_empty()); // nothing left
        // The browser's wording counts as busy too.
        assert!(is_busy(&crate::DeviceError::Bluetooth(
            "NetworkError: GATT operation already in progress.".into()
        )));
        assert!(!is_busy(&crate::DeviceError::Bluetooth(
            "Not connected".into()
        )));
    }

    /// An unanswered write blocks only until WRITE_TIMEOUT after its
    /// write completed, then the next goes with one warning.
    #[test]
    fn unanswered_write_times_out_after_its_completion() {
        let cp = uuids::FITNESS_MACHINE_CONTROL_POINT;
        let mut p = TrainerProtocol::new(&TRAINER, None);
        p.on_command(sim(0.01), s(0.0));
        p.on_notification(cp, &ok(0x00), s(0.1));
        p.on_notification(cp, &ok(0x07), s(0.2)); // SIM 1 % in flight
        // The write itself took 1 s (a slow stack): the wait starts after it.
        let written = p.in_flight.clone().unwrap().bytes;
        p.on_write_result(&written, Ok(()), s(1.2));
        p.on_command(sim(0.03), s(1.3));
        assert!(p.on_tick(s(2.6)).control_writes.is_empty());
        let out = p.on_tick(s(2.7));
        assert_eq!(&out.control_writes[0][3..5], &[0x2C, 0x01]); // 3 %
        assert_eq!(out.warnings.len(), 1);
    }

    /// Rate limit and repeats: targets at most every MIN_TARGET_INTERVAL;
    /// the value the trainer just took is not written again.
    #[test]
    fn targets_are_rate_limited_and_repeats_skipped() {
        let cp = uuids::FITNESS_MACHINE_CONTROL_POINT;
        let mut p = TrainerProtocol::new(&TRAINER, None);
        p.on_command(sim(0.01), s(0.0));
        p.on_notification(cp, &ok(0x00), s(0.01));
        let out = p.on_notification(cp, &ok(0x07), s(0.02));
        assert_eq!(out.control_writes.len(), 1);
        p.on_notification(cp, &ok(0x11), s(0.05)); // fast trainer
        // The same 1 % again: skipped.
        assert!(p.on_command(sim(0.01), s(0.1)).control_writes.is_empty());
        assert!(p.on_tick(s(0.12)).control_writes.is_empty());
        // 2 % right away: waits for the interval.
        assert!(p.on_command(sim(0.02), s(0.15)).control_writes.is_empty());
        assert!(p.on_tick(s(0.2)).control_writes.is_empty());
        assert_eq!(p.on_tick(s(0.27)).control_writes.len(), 1);
        p.on_notification(cp, &ok(0x11), s(0.3));
        // After the repeat window the same value is sent again (keep-alive).
        assert_eq!(p.on_command(sim(0.02), s(2.4)).control_writes.len(), 1);
        p.on_notification(cp, &ok(0x11), s(2.45));
        // Count over a burst: 100 commands in 5 s → at most 4 per second.
        let mut sent = 0;
        for i in 0..100 {
            let t = 3.0 + 0.05 * i as f64;
            let mut out = p.on_command(sim(0.001 * i as f64), s(t));
            out.control_writes.extend(p.on_tick(s(t)).control_writes);
            for w in &out.control_writes {
                sent += 1;
                p.on_notification(cp, &ok(w[0]), s(t + 0.01));
            }
        }
        assert!((16..=21).contains(&sent), "{sent}");
    }

    #[test]
    fn unsupported_targets_and_missing_control_point() {
        // Features say: simulation supported, power target not.
        let features = Features {
            machine: 0,
            target_setting: 1 << 13,
        };
        let mut p = TrainerProtocol::new(&TRAINER, Some(features));
        let out = p.on_command(DeviceCommand::SetTargetPower(200.0), s(0.0));
        assert!(out.control_writes.is_empty() && !out.warnings.is_empty());
        assert_eq!(
            p.on_command(sim(0.0), s(0.0)).control_writes,
            vec![vec![0x00]]
        );

        let mut meter = TrainerProtocol::new(&[uuids::CYCLING_POWER_MEASUREMENT], None);
        let out = meter.on_command(sim(0.05), s(0.0));
        assert!(out.control_writes.is_empty() && !out.warnings.is_empty());
        // Non-trainer commands are ignored silently.
        assert_eq!(
            meter.on_command(DeviceCommand::SetVirtualPower(1.0), s(0.0)),
            Output::default()
        );
    }

    fn windy(grade: f64, wind_speed_mps: f64, wind_grade: f64) -> DeviceCommand {
        DeviceCommand::SetSimulation(SimulationParameters {
            grade,
            wind_speed_mps,
            crr: 0.004,
            cw_kg_per_m: 0.51,
            mass_kg: 83.0,
            wind_grade,
        })
    }

    /// Spec §14 Phase 9, S6 / Q5: an FTMS trainer with the SIM parameters
    /// gets the headwind in its wind speed field and the road's gradient.
    #[test]
    fn ftms_trainer_gets_the_wind() {
        let features = Features {
            machine: 0,
            target_setting: (1 << 13) | (1 << 1),
        };
        let mut p = TrainerProtocol::new(&TRAINER, Some(features));
        assert!(p.takes_wind());
        p.on_command(windy(0.03, 6.5, 0.055), s(0.0));
        p.on_notification(uuids::FITNESS_MACHINE_CONTROL_POINT, &ok(0x00), s(0.1));
        let out = p.on_notification(uuids::FITNESS_MACHINE_CONTROL_POINT, &ok(0x07), s(0.2));
        // 6.5 m/s = 6500 = 0x1964; 3 % = 300 = 0x012C.
        assert_eq!(
            out.control_writes,
            vec![vec![0x11, 0x64, 0x19, 0x2C, 0x01, 0x28, 0x33]]
        );
        p.on_notification(uuids::FITNESS_MACHINE_CONTROL_POINT, &ok(0x11), s(0.3));
        // A tailwind: −4 m/s = −4000 = 0xF060.
        let out = p.on_command(windy(0.03, -4.0, 0.01), s(1.0));
        assert_eq!(
            out.control_writes,
            vec![vec![0x11, 0x60, 0xF0, 0x2C, 0x01, 0x28, 0x33]]
        );
    }

    /// Q5: an FTMS trainer without the SIM parameters but with an
    /// inclination target gets the gradient with the wind folded in.
    #[test]
    fn trainer_without_wind_gets_the_folded_gradient() {
        let features = Features {
            machine: 0,
            target_setting: 1 << 1,
        };
        let mut p = TrainerProtocol::new(&TRAINER, Some(features));
        assert!(!p.takes_wind());
        assert_eq!(
            p.on_command(windy(0.03, 6.5, 0.055), s(0.0)).control_writes,
            vec![vec![ftms::op::REQUEST_CONTROL]]
        );
        p.on_notification(uuids::FITNESS_MACHINE_CONTROL_POINT, &ok(0x00), s(0.1));
        let out = p.on_notification(uuids::FITNESS_MACHINE_CONTROL_POINT, &ok(0x07), s(0.2));
        // 5.5 % = 55 × 0.1 % = 0x37.
        assert_eq!(out.control_writes, vec![vec![0x03, 0x37, 0x00]]);
        // Neither SIM nor inclination: a warning, nothing written.
        let none = Features {
            machine: 0,
            target_setting: 1 << 3,
        };
        let mut q = TrainerProtocol::new(&TRAINER, Some(none));
        let out = q.on_command(windy(0.03, 6.5, 0.055), s(0.0));
        assert!(out.control_writes.is_empty() && !out.warnings.is_empty());
    }

    /// Q5 on a Wahoo trainer: its wind speed request when the wind changes,
    /// before the gradient.
    #[test]
    fn wahoo_trainer_gets_the_wind() {
        let mut p = TrainerProtocol::new(&WAHOO_KICKR, None);
        assert!(p.takes_wind());
        let reply = |p: &mut TrainerProtocol, op: u8, t: f64| {
            p.on_notification(uuids::WAHOO_TRAINER_CONTROL, &[0x01, op, 1], s(t))
        };
        p.on_command(windy(0.0, 5.0, 0.02), s(0.0)); // unlock
        assert_eq!(reply(&mut p, 0x20, 0.1).control_writes[0][0], 0x43);
        // 5 m/s + 32.768 = 37.768 → 37768 = 0x9388.
        assert_eq!(
            reply(&mut p, 0x43, 0.2).control_writes,
            vec![vec![0x47, 0x88, 0x93]]
        );
        assert_eq!(
            reply(&mut p, 0x47, 0.3).control_writes,
            vec![vec![0x46, 0x00, 0x80]]
        );
        reply(&mut p, 0x46, 0.4);
        // The same wind and gradient within REPEAT_WINDOW: nothing.
        assert!(
            p.on_command(windy(0.0, 5.0, 0.02), s(1.0))
                .control_writes
                .is_empty()
        );
        // After it (the keep-alive): only the gradient.
        assert_eq!(
            p.on_command(windy(0.0, 5.0, 0.02), s(2.5)).control_writes,
            vec![vec![0x46, 0x00, 0x80]]
        );
        reply(&mut p, 0x46, 2.6);
        // Calm again: wind 0 = 32768 = 0x8000.
        assert_eq!(
            p.on_command(windy(0.0, 0.0, 0.0), s(3.0)).control_writes,
            vec![vec![0x47, 0x00, 0x80]]
        );
    }

    #[test]
    fn dedicated_heart_rate_sensor_wins_over_ftms_field() {
        let mut p = TrainerProtocol::new(
            &[uuids::INDOOR_BIKE_DATA, uuids::HEART_RATE_MEASUREMENT],
            None,
        );
        let out = p.on_notification(
            uuids::INDOOR_BIKE_DATA,
            &[0x40, 0x02, 0x00, 0x00, 0xFA, 0x00, 0x8E],
            s(0.0),
        );
        assert_eq!(out.events.len(), 1); // power only
        let out = p.on_notification(uuids::HEART_RATE_MEASUREMENT, &[0x00, 0x48], s(0.1));
        assert_eq!(
            out.events,
            vec![DeviceEvent::HeartRate {
                bpm: 72.0,
                timestamp: s(0.1)
            }]
        );
    }

    const WAHOO_KICKR: [u16; 2] = [
        uuids::CYCLING_POWER_MEASUREMENT,
        uuids::WAHOO_TRAINER_CONTROL,
    ];

    #[test]
    fn wahoo_trainer_without_ftms() {
        let mut p = TrainerProtocol::new(&WAHOO_KICKR, None);
        assert_eq!(p.describe(), "smart trainer (Wahoo control)");
        assert_eq!(p.control_characteristic(), uuids::WAHOO_TRAINER_CONTROL);
        assert_eq!(
            p.subscriptions(),
            vec![
                uuids::CYCLING_POWER_MEASUREMENT,
                uuids::WAHOO_TRAINER_CONTROL
            ]
        );
        let reply = |p: &mut TrainerProtocol, op: u8, result: u8, t: f64| {
            p.on_notification(uuids::WAHOO_TRAINER_CONTROL, &[0x01, op, result], s(t))
        };
        // First SIM command: unlock, SIM mode, gradient, one after the other.
        assert_eq!(
            p.on_command(sim(0.0), s(0.0)).control_writes,
            vec![vec![0x20, 0xEE, 0xFC]]
        );
        // Unlock answered with result 2 (not needed) is fine.
        let out = reply(&mut p, 0x20, 2, 0.1);
        assert!(out.warnings.is_empty());
        assert_eq!(
            out.control_writes,
            vec![vec![0x43, 0x6C, 0x20, 0x28, 0x00, 0xFE, 0x01]] // 83 kg, 0.004, 0.51
        );
        assert_eq!(
            reply(&mut p, 0x43, 1, 0.2).control_writes,
            vec![vec![0x46, 0x00, 0x80]]
        );
        assert!(reply(&mut p, 0x46, 1, 0.3).control_writes.is_empty());
        // Next gradient only.
        assert_eq!(
            p.on_command(sim(0.05), s(1.0)).control_writes,
            vec![vec![0x46, 0x66, 0x86]]
        );
        reply(&mut p, 0x46, 1, 1.1);
        // ERG, then back to SIM: the SIM parameters are sent again.
        assert_eq!(
            p.on_command(DeviceCommand::SetTargetPower(120.0), s(2.0))
                .control_writes,
            vec![vec![0x42, 0x78, 0x00]]
        );
        reply(&mut p, 0x42, 1, 2.1);
        assert_eq!(p.on_command(sim(0.0), s(3.0)).control_writes[0][0], 0x43);
        assert_eq!(reply(&mut p, 0x43, 1, 3.1).control_writes[0][0], 0x46);
        // A rejected request is reported.
        assert_eq!(reply(&mut p, 0x46, 3, 3.2).warnings.len(), 1);
    }

    /// The rider profile's weight (spec §3.2.1) reaches a Wahoo trainer as
    /// the SIM mode mass; another weight sends the SIM mode again. FTMS has
    /// no mass field: there only the gradient goes out.
    #[test]
    fn rider_weight_is_the_wahoo_sim_mass() {
        let with_mass = |mass_kg: f64| {
            DeviceCommand::SetSimulation(SimulationParameters {
                grade: 0.0,
                wind_speed_mps: 0.0,
                crr: 0.004,
                cw_kg_per_m: 0.51,
                mass_kg,
                wind_grade: 0.0,
            })
        };
        let reply = |p: &mut TrainerProtocol, op: u8, t: f64| {
            p.on_notification(uuids::WAHOO_TRAINER_CONTROL, &[0x01, op, 1], s(t))
        };
        let mut p = TrainerProtocol::new(&WAHOO_KICKR, None);
        p.on_command(with_mass(66.0), s(0.0)); // unlock
        let out = reply(&mut p, 0x20, 0.1);
        // 66 kg = 6600 = 0x19C8 (little endian), then crr and cw.
        assert_eq!(
            out.control_writes,
            vec![vec![0x43, 0xC8, 0x19, 0x28, 0x00, 0xFE, 0x01]]
        );
        reply(&mut p, 0x43, 0.2);
        reply(&mut p, 0x46, 0.3);
        // Same mass (after the repeat window): only the gradient.
        assert_eq!(
            p.on_command(with_mass(66.0), s(2.5)).control_writes[0][0],
            0x46
        );
        reply(&mut p, 0x46, 2.6);
        // 120 kg + 8 kg bike: SIM mode again with 12800 = 0x3200.
        assert_eq!(
            p.on_command(with_mass(128.0), s(3.0)).control_writes,
            vec![vec![0x43, 0x00, 0x32, 0x28, 0x00, 0xFE, 0x01]]
        );
    }

    /// Gradients arriving faster than the trainer answers: only the newest
    /// queued one is sent (recorded failure: a second write before the
    /// answer is rejected with ATT error 0x80).
    #[test]
    fn queued_targets_are_replaced_and_unanswered_writes_time_out() {
        let mut p = TrainerProtocol::new(&WAHOO_KICKR, None);
        p.on_command(sim(0.0), s(0.0)); // unlock in flight
        for (i, g) in [0.01, 0.02, 0.03].iter().enumerate() {
            assert!(
                p.on_command(sim(*g), s(0.1 + i as f64 * 0.1))
                    .control_writes
                    .is_empty()
            );
        }
        // Queue: SIM mode, then one gradient (3 %), not three.
        let out = p.on_notification(uuids::WAHOO_TRAINER_CONTROL, &[1, 0x20, 1], s(0.5));
        assert_eq!(out.control_writes[0][0], 0x43);
        let out = p.on_notification(uuids::WAHOO_TRAINER_CONTROL, &[1, 0x43, 1, 0], s(0.6));
        assert_eq!(
            out.control_writes,
            vec![wahoo::Request::Grade(0.03).encode()]
        );
        // No answer: after the timeout the next write goes out anyway.
        p.on_command(DeviceCommand::SetTargetPower(150.0), s(0.7));
        assert!(p.on_tick(s(1.0)).control_writes.is_empty());
        let out = p.on_tick(s(0.6 + WRITE_TIMEOUT.as_secs_f64()));
        assert_eq!(out.control_writes, vec![vec![0x42, 0x96, 0x00]]);
        assert!(!out.warnings.is_empty());
    }

    /// A workout on an FTMS trainer: ERG targets while the previous one is
    /// unanswered collapse to the newest; SIM takes over after the workout.
    #[test]
    fn ftms_workout_erg_targets_then_back_to_sim() {
        let mut p = TrainerProtocol::new(&TRAINER, None);
        let cp = uuids::FITNESS_MACHINE_CONTROL_POINT;
        p.on_command(DeviceCommand::SetTargetPower(150.0), s(0.0));
        assert_eq!(
            p.on_notification(cp, &ok(0x00), s(0.1)).control_writes,
            vec![vec![ftms::op::START_OR_RESUME]]
        );
        assert_eq!(
            p.on_notification(cp, &ok(0x07), s(0.2)).control_writes,
            vec![vec![0x05, 0x96, 0x00]] // 150 W
        );
        for (i, w) in [160.0, 170.0, 250.0].iter().enumerate() {
            let out = p.on_command(DeviceCommand::SetTargetPower(*w), s(0.3 + i as f64 * 0.1));
            assert!(out.control_writes.is_empty());
        }
        assert_eq!(
            p.on_notification(cp, &ok(0x05), s(0.7)).control_writes,
            vec![vec![0x05, 0xFA, 0x00]] // only the newest: 250 W
        );
        p.on_notification(cp, &ok(0x05), s(0.8));
        // Workout over: SIM again, without a new control request.
        let out = p.on_command(sim(0.02), s(1.0));
        assert_eq!(out.control_writes.len(), 1);
        assert_eq!(
            out.control_writes[0][0],
            ftms::op::SET_INDOOR_BIKE_SIMULATION
        );
        assert_eq!(p.control_state(), ControlState::Granted);
    }

    #[test]
    fn ftms_is_preferred_over_wahoo_control() {
        let mut both = TRAINER.to_vec();
        both.push(uuids::WAHOO_TRAINER_CONTROL);
        let p = TrainerProtocol::new(&both, None);
        assert_eq!(
            p.control_characteristic(),
            uuids::FITNESS_MACHINE_CONTROL_POINT
        );
        assert_eq!(p.describe(), "smart trainer (FTMS)");
    }
}
