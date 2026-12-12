//! The Elite Sterzo Smart steering plate over a [`GattLink`] (spec 3.4.3):
//! the handshake as a pure state machine ([`SterzoProtocol`]), its loop
//! ([`run`], chosen by [`super::runner::run`] when a device has the
//! Sterzo's angle characteristic, so the btleplug and the Web Bluetooth
//! backends and the reconnects of [`super::runner::supervise`] are the
//! trainers'), and a simulated plate for tests ([`sim::SimSterzo`]).
//!
//! What goes to the app: [`DeviceEvent::Connected`], then
//! [`DeviceEvent::Steerer`] (serial number, battery, unlocked) and the raw
//! angles as [`DeviceEvent::Steering`]. A refused or unanswered handshake
//! ends the run with [`DeviceError::HandshakeRefused`] /
//! [`DeviceError::HandshakeSilent`] (the menu's status; the supervisor
//! tries again with a new connection, which brings a new challenge).

use std::pin::pin;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::Duration;

use futures::StreamExt;
use futures::future::{Either, select};
use web_time::Instant;

use super::runner::{GattLink, RunEnd, Timer, WarnLimiter};
use crate::gatt::sterzo::{self, Reply};
use crate::gatt::uuids;
use crate::{DeviceCommand, DeviceError, DeviceEvent, SerialNo, SteererInfo};

/// What the device is, for the menu (`DeviceEvent::Connected`).
pub const KIND: &str = "steering plate (Elite Sterzo)";

/// How long the plate may take to answer a handshake step.
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(2);

/// How often the challenge is asked for before giving up.
pub const MAX_ASKS: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    /// Not started yet.
    Idle,
    /// `03 10` written, waiting for the challenge.
    Asking { since: Duration, asks: u32 },
    /// The answer written, waiting for `ff` / `fe`.
    Answered { since: Duration },
    /// Accepted; `02 02` written.
    Unlocked,
}

/// What the protocol asks the runner to do.
#[derive(Debug, Default)]
pub struct Output {
    /// Writes to the command characteristic, in order.
    pub writes: Vec<Vec<u8>>,
    pub events: Vec<DeviceEvent>,
    pub warnings: Vec<String>,
    /// The run ends with this error (handshake refused or not answered).
    pub fail: Option<DeviceError>,
}

/// The Sterzo's handshake and data, without Bluetooth (pure).
#[derive(Debug)]
pub struct SterzoProtocol {
    phase: Phase,
    info: SteererInfo,
}

impl Default for SterzoProtocol {
    fn default() -> Self {
        Self::new()
    }
}

impl SterzoProtocol {
    pub fn new() -> Self {
        Self {
            phase: Phase::Idle,
            info: SteererInfo::default(),
        }
    }

    /// Whether the handshake was accepted.
    pub fn unlocked(&self) -> bool {
        self.phase == Phase::Unlocked
    }

    pub fn info(&self) -> SteererInfo {
        self.info
    }

    /// The characteristics to subscribe to, of those `available`: the
    /// replies first (the challenge must not be missed), then the angle;
    /// the battery level is subscribed by the runner (optional).
    pub fn subscriptions(available: &[u16]) -> Vec<u16> {
        [uuids::STERZO_REPLY, uuids::STERZO_ANGLE]
            .into_iter()
            .filter(|c| available.contains(c))
            .collect()
    }

    /// A value read before the start (serial number, battery level).
    pub fn on_read(&mut self, characteristic: u16, value: &[u8]) -> Option<DeviceEvent> {
        let before = self.info;
        match characteristic {
            uuids::SERIAL_NUMBER => self.info.serial = SerialNo::from_bytes(value),
            uuids::BATTERY_LEVEL => {
                if let Some(&pct) = value.first() {
                    self.info.battery_pct = Some(pct.min(100));
                }
            }
            _ => {}
        }
        (self.info != before && self.phase != Phase::Idle)
            .then_some(DeviceEvent::Steerer(self.info))
    }

    /// Subscribed: the plate's state and the request for the challenge.
    pub fn start(&mut self, now: Duration) -> Output {
        self.phase = Phase::Asking {
            since: now,
            asks: 1,
        };
        Output {
            writes: vec![sterzo::REQUEST_CHALLENGE.to_vec()],
            events: vec![DeviceEvent::Steerer(self.info)],
            ..Output::default()
        }
    }

    pub fn on_notification(&mut self, characteristic: u16, value: &[u8], now: Duration) -> Output {
        let mut out = Output::default();
        match characteristic {
            uuids::STERZO_ANGLE => match sterzo::parse_angle(value) {
                Ok(a) if a.is_finite() && a.abs() <= 90.0 => {
                    out.events.push(DeviceEvent::Steering {
                        angle_deg: f64::from(a),
                        timestamp: now,
                    })
                }
                Ok(a) => out.warnings.push(format!("Sterzo: angle {a} out of range")),
                Err(e) => out.warnings.push(format!("Sterzo angle: {e}")),
            },
            uuids::STERZO_REPLY => match Reply::parse(value) {
                Reply::Challenge(c) => {
                    if self.phase != Phase::Unlocked {
                        out.writes.push(sterzo::answer(c).to_vec());
                        self.phase = Phase::Answered { since: now };
                    }
                }
                Reply::Accepted => {
                    if self.phase != Phase::Unlocked {
                        self.phase = Phase::Unlocked;
                        self.info.unlocked = true;
                        out.writes.push(sterzo::ENABLE_FAST.to_vec());
                        out.events.push(DeviceEvent::Steerer(self.info));
                    }
                }
                Reply::Refused => {
                    if self.phase != Phase::Unlocked {
                        out.fail = Some(DeviceError::HandshakeRefused);
                    }
                }
                Reply::Other => out
                    .warnings
                    .push(format!("Sterzo: unknown reply {value:02x?}")),
            },
            uuids::BATTERY_LEVEL => {
                if let Some(e) = self.on_read(characteristic, value) {
                    out.events.push(e);
                }
            }
            _ => {}
        }
        out
    }

    /// Time passes: asks again for an unanswered challenge (up to
    /// [`MAX_ASKS`] times), then gives up.
    pub fn on_tick(&mut self, now: Duration) -> Output {
        let mut out = Output::default();
        match self.phase {
            Phase::Asking { since, asks } if now.saturating_sub(since) >= ANSWER_TIMEOUT => {
                if asks < MAX_ASKS {
                    out.warnings
                        .push("Sterzo: no challenge yet, asking again".into());
                    out.writes.push(sterzo::REQUEST_CHALLENGE.to_vec());
                    self.phase = Phase::Asking {
                        since: now,
                        asks: asks + 1,
                    };
                } else {
                    out.fail = Some(DeviceError::HandshakeSilent);
                }
            }
            Phase::Answered { since } if now.saturating_sub(since) >= ANSWER_TIMEOUT => {
                out.fail = Some(DeviceError::HandshakeSilent);
            }
            _ => {}
        }
        out
    }
}

const TICK: Duration = Duration::from_millis(100);
const CONNECTION_CHECK: Duration = Duration::from_secs(1);

/// Runs the plate on `link` until shutdown, a disconnect or a failed
/// handshake (an error: the supervisor reports it and connects again).
pub async fn run<L: GattLink, T: Timer>(
    link: &L,
    commands: &Receiver<DeviceCommand>,
    events: &Sender<DeviceEvent>,
    started: Instant,
    timer: &T,
) -> Result<RunEnd, DeviceError> {
    let available = link.characteristics();
    let mut protocol = SterzoProtocol::new();
    for c in [uuids::SERIAL_NUMBER, uuids::BATTERY_LEVEL] {
        if available.contains(&c) {
            match link.read(c).await {
                Ok(v) => {
                    protocol.on_read(c, &v);
                }
                Err(e) => tracing::warn!("Sterzo: reading 0x{c:04x} failed: {e}"),
            }
        }
    }
    let mut stream = link.notifications().await?;
    for c in SterzoProtocol::subscriptions(&available) {
        link.subscribe(c).await?;
    }
    if available.contains(&uuids::BATTERY_LEVEL)
        && let Err(e) = link.subscribe(uuids::BATTERY_LEVEL).await
    {
        tracing::debug!("Sterzo: no battery notifications: {e}");
    }
    tracing::info!(kind = KIND, "BLE device ready");
    let _ = events.send(DeviceEvent::Connected { kind: KIND });
    let mut log = WarnLimiter::default();
    let out = protocol.start(started.elapsed());
    apply(link, events, &mut log, started, out).await?;
    let mut tick = pin!(timer.sleep(TICK));
    let mut last_check = Instant::now();
    loop {
        match select(stream.next(), tick.as_mut()).await {
            Either::Left((Some((c, value)), _)) => {
                let out = protocol.on_notification(c, &value, started.elapsed());
                apply(link, events, &mut log, started, out).await?;
            }
            Either::Left((None, _)) => return Ok(RunEnd::Disconnected),
            Either::Right(((), _)) => {
                tick.set(timer.sleep(TICK));
                loop {
                    match commands.try_recv() {
                        Ok(DeviceCommand::Shutdown) | Err(TryRecvError::Disconnected) => {
                            return Ok(RunEnd::Shutdown);
                        }
                        Ok(_) => {} // nothing to control on a plate
                        Err(TryRecvError::Empty) => break,
                    }
                }
                let out = protocol.on_tick(started.elapsed());
                apply(link, events, &mut log, started, out).await?;
                if last_check.elapsed() >= CONNECTION_CHECK {
                    last_check = Instant::now();
                    if !link.is_connected().await {
                        return Ok(RunEnd::Disconnected);
                    }
                }
            }
        }
    }
}

async fn apply<L: GattLink>(
    link: &L,
    events: &Sender<DeviceEvent>,
    log: &mut WarnLimiter,
    started: Instant,
    out: Output,
) -> Result<(), DeviceError> {
    for w in out.warnings {
        if let Some(line) = log.admit(&w, started.elapsed()) {
            tracing::warn!("{line}");
        }
    }
    for e in out.events {
        let _ = events.send(e);
    }
    for value in out.writes {
        tracing::debug!(?value, "Sterzo command");
        if let Err(e) = link.write(uuids::STERZO_COMMAND, &value).await {
            tracing::warn!("Sterzo: command write failed: {e}");
        }
    }
    match out.fail {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

pub mod sim {
    //! A simulated Sterzo Smart (spec 3.4.3) for tests: the handshake as
    //! the real plate answers it – the challenge, `ff` for the table's
    //! answer, `fe` for a wrong one, silence after two wrong answers in
    //! one connection – and the angle rate that `02 02` raises from ~16 to
    //! ~33 Hz.

    use std::cell::{Cell, RefCell};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

    use super::super::runner::{GattLink, Notifications};
    use crate::DeviceError;
    use crate::gatt::{sterzo, uuids};

    type Notification = (u16, Vec<u8>);

    /// Angles per second before the handshake.
    pub const SLOW_HZ: u32 = 16;
    /// Angles per second after `02 02`.
    pub const FAST_HZ: u32 = 33;

    pub struct SimSterzo {
        /// The challenge it sends (the same within a connection).
        pub challenge: u16,
        /// A plate whose answers differ from the table (every answer is
        /// wrong).
        pub refuse: bool,
        /// Never answers commands.
        pub silent: bool,
        pub serial: String,
        pub battery_pct: Cell<u8>,
        pub writes: RefCell<Vec<Vec<u8>>>,
        pub subscribed: RefCell<Vec<u16>>,
        wrong: Cell<u32>,
        unlocked: Cell<bool>,
        fast: Cell<bool>,
        tx: UnboundedSender<Notification>,
        rx: RefCell<Option<UnboundedReceiver<Notification>>>,
        pub connected: Arc<AtomicBool>,
    }

    impl SimSterzo {
        pub fn new(challenge: u16) -> Self {
            let (tx, rx) = unbounded();
            Self {
                challenge,
                refuse: false,
                silent: false,
                serial: "SIM-0001".into(),
                battery_pct: Cell::new(39),
                writes: RefCell::new(Vec::new()),
                subscribed: RefCell::new(Vec::new()),
                wrong: Cell::new(0),
                unlocked: Cell::new(false),
                fast: Cell::new(false),
                tx,
                rx: RefCell::new(Some(rx)),
                connected: Arc::new(AtomicBool::new(true)),
            }
        }

        /// Whether it stopped answering (two wrong answers).
        pub fn locked(&self) -> bool {
            self.wrong.get() >= 2
        }

        pub fn unlocked(&self) -> bool {
            self.unlocked.get()
        }

        /// Angles per second it sends now.
        pub fn rate_hz(&self) -> u32 {
            if self.fast.get() { FAST_HZ } else { SLOW_HZ }
        }

        /// A sender for notifications from the test.
        pub fn notifier(&self) -> UnboundedSender<Notification> {
            self.tx.clone()
        }

        /// Sends one angle (degrees, negative = left).
        pub fn send_angle(&self, deg: f32) {
            let _ = self
                .tx
                .unbounded_send((uuids::STERZO_ANGLE, deg.to_le_bytes().to_vec()));
        }

        /// The battery drops: a notification.
        pub fn set_battery(&self, pct: u8) {
            self.battery_pct.set(pct);
            let _ = self.tx.unbounded_send((uuids::BATTERY_LEVEL, vec![pct]));
        }

        fn reply(&self, v: Vec<u8>) {
            let _ = self.tx.unbounded_send((uuids::STERZO_REPLY, v));
        }
    }

    impl GattLink for SimSterzo {
        fn characteristics(&self) -> Vec<u16> {
            vec![
                uuids::BATTERY_LEVEL,
                uuids::SERIAL_NUMBER,
                uuids::STERZO_ANGLE,
                uuids::STERZO_COMMAND,
                uuids::STERZO_REPLY,
            ]
        }
        async fn read(&self, c: u16) -> Result<Vec<u8>, DeviceError> {
            match c {
                uuids::SERIAL_NUMBER => Ok(self.serial.as_bytes().to_vec()),
                uuids::BATTERY_LEVEL => Ok(vec![self.battery_pct.get()]),
                _ => Err(DeviceError::Bluetooth(format!("cannot read 0x{c:04x}"))),
            }
        }
        async fn write(&self, c: u16, value: &[u8]) -> Result<(), DeviceError> {
            if c != uuids::STERZO_COMMAND {
                return Err(DeviceError::Bluetooth(format!("cannot write 0x{c:04x}")));
            }
            self.writes.borrow_mut().push(value.to_vec());
            if self.silent || self.locked() {
                return Ok(());
            }
            match value {
                [0x03, 0x10] => {
                    let [hi, lo] = self.challenge.to_be_bytes();
                    self.reply(vec![0x03, 0x10, hi, lo]);
                }
                [0x03, 0x11, a, b] => {
                    let right = sterzo::answer(self.challenge);
                    if !self.refuse && [*a, *b] == right[2..] {
                        self.unlocked.set(true);
                        self.reply(vec![0x03, 0x11, 0xFF]);
                    } else {
                        self.wrong.set(self.wrong.get() + 1);
                        self.reply(vec![0x03, 0x11, 0xFE]);
                    }
                }
                [0x02, 0x02] if self.unlocked.get() => self.fast.set(true),
                _ => {}
            }
            Ok(())
        }
        async fn subscribe(&self, c: u16) -> Result<(), DeviceError> {
            self.subscribed.borrow_mut().push(c);
            Ok(())
        }
        async fn notifications(&self) -> Result<Notifications, DeviceError> {
            let rx = self
                .rx
                .borrow_mut()
                .take()
                .expect("notifications() called once");
            Ok(Box::pin(rx))
        }
        async fn is_connected(&self) -> bool {
            self.connected.load(Ordering::SeqCst)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::sim::{FAST_HZ, SLOW_HZ, SimSterzo};
    use super::*;
    use crate::ble::runner::TokioTimer;
    use crate::gatt::sterzo::answer;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn handshake_accepted_unlocks_the_fast_stream() {
        let mut p = SterzoProtocol::new();
        assert!(p.on_read(uuids::SERIAL_NUMBER, b"ES1234567\0").is_none());
        p.on_read(uuids::BATTERY_LEVEL, &[39]);
        let out = p.start(ms(0));
        assert_eq!(out.writes, vec![vec![0x03, 0x10]]);
        let DeviceEvent::Steerer(i) = out.events[0] else {
            panic!("{:?}", out.events)
        };
        assert_eq!(i.serial.unwrap().as_str(), "ES1234567");
        assert_eq!(i.battery_pct, Some(39));
        assert!(!i.unlocked);
        // The challenge is big-endian.
        let out = p.on_notification(uuids::STERZO_REPLY, &[0x03, 0x10, 0xC2, 0xC3], ms(50));
        assert_eq!(out.writes, vec![answer(0xC2C3).to_vec()]);
        let out = p.on_notification(uuids::STERZO_REPLY, &[0x03, 0x11, 0xFF], ms(100));
        assert_eq!(out.writes, vec![vec![0x02, 0x02]]);
        assert!(p.unlocked());
        assert!(matches!(out.events[..], [DeviceEvent::Steerer(i)] if i.unlocked));
        // Angles, and the battery notification.
        let out = p.on_notification(uuids::STERZO_ANGLE, &(-32.5f32).to_le_bytes(), ms(130));
        assert_eq!(
            out.events,
            vec![DeviceEvent::Steering {
                angle_deg: -32.5,
                timestamp: ms(130)
            }]
        );
        let out = p.on_notification(uuids::BATTERY_LEVEL, &[22], ms(200));
        assert!(matches!(out.events[..], [DeviceEvent::Steerer(i)] if i.battery_pct == Some(22)));
        // Nothing times out once unlocked.
        let out = p.on_tick(ms(60_000));
        assert!(out.writes.is_empty() && out.events.is_empty() && out.fail.is_none());
    }

    #[test]
    fn refused_and_silent_handshakes_fail_with_a_reason() {
        let mut p = SterzoProtocol::new();
        p.start(ms(0));
        p.on_notification(uuids::STERZO_REPLY, &[0x03, 0x10, 0, 1], ms(10));
        let out = p.on_notification(uuids::STERZO_REPLY, &[0x03, 0x11, 0xFE], ms(20));
        assert!(matches!(out.fail, Some(DeviceError::HandshakeRefused)));
        // No challenge: asked three times, then given up.
        let mut p = SterzoProtocol::new();
        p.start(ms(0));
        assert!(p.on_tick(ms(1_900)).writes.is_empty());
        assert_eq!(p.on_tick(ms(2_000)).writes, vec![vec![0x03, 0x10]]);
        assert_eq!(p.on_tick(ms(4_000)).writes, vec![vec![0x03, 0x10]]);
        assert!(matches!(
            p.on_tick(ms(6_000)).fail,
            Some(DeviceError::HandshakeSilent)
        ));
        // An answer without a verdict.
        let mut p = SterzoProtocol::new();
        p.start(ms(0));
        p.on_notification(uuids::STERZO_REPLY, &[0x03, 0x10, 0, 1], ms(10));
        assert!(p.on_tick(ms(1_000)).fail.is_none());
        assert!(matches!(
            p.on_tick(ms(2_100)).fail,
            Some(DeviceError::HandshakeSilent)
        ));
    }

    #[test]
    fn bad_angles_are_dropped_with_a_warning() {
        let mut p = SterzoProtocol::new();
        for v in [
            vec![0, 0],
            f32::NAN.to_le_bytes().to_vec(),
            400f32.to_le_bytes().to_vec(),
        ] {
            let out = p.on_notification(uuids::STERZO_ANGLE, &v, ms(0));
            assert!(out.events.is_empty() && out.warnings.len() == 1, "{v:?}");
        }
    }

    /// The simulated plate as the real one: the same challenge within a
    /// connection, and silence after two wrong answers.
    #[test]
    fn the_simulated_plate_locks_after_two_wrong_answers() {
        let s = SimSterzo::new(0xC2C3);
        let rx = futures::executor::block_on(s.notifications()).unwrap();
        let mut rx = futures::executor::block_on_stream(rx);
        let w = |v: &[u8]| futures::executor::block_on(s.write(uuids::STERZO_COMMAND, v)).unwrap();
        w(&[0x03, 0x10]);
        assert_eq!(rx.next().unwrap().1, vec![0x03, 0x10, 0xC2, 0xC3]);
        w(&[0x03, 0x11, 0, 0]);
        assert_eq!(rx.next().unwrap().1, vec![0x03, 0x11, 0xFE]);
        w(&[0x03, 0x10]);
        assert_eq!(rx.next().unwrap().1, vec![0x03, 0x10, 0xC2, 0xC3]);
        w(&[0x03, 0x11, 0, 0]);
        assert_eq!(rx.next().unwrap().1, vec![0x03, 0x11, 0xFE]);
        assert!(s.locked());
        // Locked: even the right answer gets no reply.
        w(&answer(0xC2C3));
        w(&[0x03, 0x10]);
        s.send_angle(1.0);
        assert_eq!(rx.next().unwrap().0, uuids::STERZO_ANGLE);
        assert!(!s.unlocked());
        assert_eq!(s.rate_hz(), SLOW_HZ);
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
    }

    /// The runner against the simulated plate: connected, the plate's
    /// state, the handshake with the table's answer, `02 02` (the fast
    /// rate), the angles and the battery – until shutdown.
    #[test]
    fn runner_unlocks_the_simulated_plate() {
        let s = SimSterzo::new(0x1234);
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let end = rt().block_on(async {
            let run = run(&s, &cmd_rx, &ev_tx, Instant::now(), &TokioTimer);
            let script = async {
                tokio::time::sleep(ms(150)).await;
                assert!(s.unlocked());
                assert_eq!(s.rate_hz(), FAST_HZ);
                s.send_angle(-2.2);
                s.send_angle(34.4);
                s.set_battery(22);
                tokio::time::sleep(ms(150)).await;
                cmd_tx.send(DeviceCommand::Shutdown).unwrap();
            };
            tokio::join!(run, script).0
        });
        assert_eq!(end.unwrap(), RunEnd::Shutdown);
        assert_eq!(
            *s.subscribed.borrow(),
            vec![
                uuids::STERZO_REPLY,
                uuids::STERZO_ANGLE,
                uuids::BATTERY_LEVEL
            ]
        );
        assert_eq!(
            *s.writes.borrow(),
            vec![vec![0x03, 0x10], answer(0x1234).to_vec(), vec![0x02, 0x02]]
        );
        let events: Vec<_> = ev_rx.try_iter().collect();
        assert_eq!(events[0], DeviceEvent::Connected { kind: KIND });
        assert!(
            matches!(events[1], DeviceEvent::Steerer(i) if !i.unlocked && i.battery_pct == Some(39) && i.serial.unwrap().as_str() == "SIM-0001")
        );
        assert!(matches!(events[2], DeviceEvent::Steerer(i) if i.unlocked));
        let angles: Vec<f64> = events
            .iter()
            .filter_map(|e| match e {
                DeviceEvent::Steering { angle_deg, .. } => Some(*angle_deg),
                _ => None,
            })
            .collect();
        assert_eq!(angles.len(), 2);
        assert!((angles[0] + 2.2).abs() < 1e-6 && (angles[1] - 34.4).abs() < 1e-5);
        assert!(
            matches!(events.last(), Some(DeviceEvent::Steerer(i)) if i.battery_pct == Some(22))
        );
    }

    /// A plate that refuses: the run ends with the reason, and the
    /// supervisor reports it before the next attempt (a new connection).
    #[test]
    fn a_refused_handshake_is_reported_and_retried() {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let attempts = std::cell::Cell::new(0);
        rt().block_on(async {
            let connect = || {
                attempts.set(attempts.get() + 1);
                let mut s = SimSterzo::new(7);
                s.refuse = true;
                async move { Ok::<_, DeviceError>(s) }
            };
            let sup = crate::ble::runner::supervise(
                connect,
                &cmd_rx,
                &ev_tx,
                &TokioTimer,
                ms(100),
                "sim sterzo",
            );
            let script = async {
                tokio::time::sleep(ms(250)).await;
                cmd_tx.send(DeviceCommand::Shutdown).unwrap();
            };
            tokio::join!(sup, script);
        });
        assert!(attempts.get() >= 2, "{}", attempts.get());
        let events: Vec<_> = ev_rx.try_iter().collect();
        assert!(events.contains(&DeviceEvent::Failed {
            reason: crate::FailReason::HandshakeRefused
        }));
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, DeviceEvent::Steerer(i) if i.unlocked))
        );
    }
}
