//! Drives a [`TrainerProtocol`] over a [`GattLink`] until disconnect or
//! shutdown ([`run`]), and reconnects ([`supervise`]). No runtime of its
//! own: the caller's executor runs it (Tokio natively, the browser's event
//! loop in the browser app) and a [`Timer`] gives it time.

use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::Duration;

use futures::future::{Either, select};
use futures::{Stream, StreamExt};
use web_time::Instant;

use super::protocol::{ControlState, Output, TrainerProtocol, is_busy};
use crate::gatt::{ftms::Features, uuids};
use crate::{DeviceCommand, DeviceError, DeviceEvent};

mod access;
pub use access::{ControlStatus, STALE_AFTER, TrainerAccess};

/// Stream of `(characteristic, value)` notifications; it ends when the
/// device disconnects (if the link knows; else [`GattLink::is_connected`]
/// tells).
pub type Notifications = Pin<Box<dyn Stream<Item = (u16, Vec<u8>)> + Send>>;

/// A connected GATT device, addressed by SIG characteristic numbers.
/// Implemented by the btleplug link, the Web Bluetooth link and test mocks.
#[allow(async_fn_in_trait)] // used on a single-threaded executor only
pub trait GattLink {
    /// Links requiring the rider to opt into control for each connection.
    fn trainer_access(&self) -> Option<&TrainerAccess> {
        None
    }

    /// SIG characteristics the device offers (after service discovery).
    fn characteristics(&self) -> Vec<u16>;
    async fn read(&self, characteristic: u16) -> Result<Vec<u8>, DeviceError>;
    /// Write with response.
    async fn write(&self, characteristic: u16, value: &[u8]) -> Result<(), DeviceError>;
    async fn subscribe(&self, characteristic: u16) -> Result<(), DeviceError>;
    async fn notifications(&self) -> Result<Notifications, DeviceError>;
    async fn is_connected(&self) -> bool;
}

/// Time for the runner: Tokio's sleep natively, `setTimeout` in the browser.
pub trait Timer {
    fn sleep(&self, duration: Duration) -> impl Future<Output = ()>;
}

/// [`Timer`] on Tokio (the native backend's runtime, the tests).
#[cfg(not(target_arch = "wasm32"))]
pub struct TokioTimer;

#[cfg(not(target_arch = "wasm32"))]
impl Timer for TokioTimer {
    fn sleep(&self, duration: Duration) -> impl Future<Output = ()> {
        tokio::time::sleep(duration)
    }
}

/// Why [`run`] returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunEnd {
    /// The app asked to stop (or dropped its command sender).
    Shutdown,
    /// The device went away.
    Disconnected,
}

const TICK: Duration = Duration::from_millis(100);
const CONNECTION_CHECK: Duration = Duration::from_secs(1);
/// How often the reconnect pause looks at the commands.
const POLL: Duration = Duration::from_millis(200);

/// Runs the protocol on `link`. `last_target` is the latest SIM/ERG command;
/// it is re-applied when a run starts (after a reconnect) and updated with
/// every new one.
pub async fn run<L: GattLink, T: Timer>(
    link: &L,
    commands: &Receiver<DeviceCommand>,
    events: &Sender<DeviceEvent>,
    started: Instant,
    last_target: &mut Option<DeviceCommand>,
    timer: &T,
) -> Result<RunEnd, DeviceError> {
    let available = link.characteristics();
    // A steering plate (spec 3.4.3) has its own protocol.
    if available.contains(&uuids::STERZO_ANGLE) {
        return super::sterzo::run(link, commands, events, started, timer).await;
    }
    let features = if available.contains(&uuids::FITNESS_MACHINE_FEATURE) {
        match link.read(uuids::FITNESS_MACHINE_FEATURE).await {
            Ok(v) => Features::parse(&v).ok(),
            Err(e) => {
                tracing::warn!("reading FTMS features failed: {e}");
                None
            }
        }
    } else {
        None
    };
    let mut protocol = TrainerProtocol::new(&available, features);
    let control = protocol.control_characteristic();
    tracing::info!(kind = protocol.describe(), "BLE device ready");
    let mut stream = link.notifications().await?;
    let access = link.trainer_access();
    let mut can_control = available.contains(&control);
    for c in protocol.subscriptions() {
        if let Err(e) = link.subscribe(c).await {
            if access.is_none()
                || !matches!(
                    c,
                    uuids::FITNESS_MACHINE_CONTROL_POINT | uuids::WAHOO_TRAINER_CONTROL
                )
            {
                return Err(e);
            }
            // Losing control indications must not take working power
            // readings away. Never write to an unacknowledged endpoint.
            if c == control {
                can_control = false;
            }
        }
    }
    // A second controller can take over without dropping the link.
    // Older trainers may only report this on the control point.
    if access.is_some()
        && can_control
        && control == uuids::FITNESS_MACHINE_CONTROL_POINT
        && available.contains(&uuids::FITNESS_MACHINE_STATUS)
        && let Err(e) = link.subscribe(uuids::FITNESS_MACHINE_STATUS).await
    {
        tracing::warn!("could not monitor FTMS control permission: {e}");
        can_control = false;
    }
    let _connection = access.map(|a| a.connect(can_control));
    if access.is_some() {
        // The supervisor also collects targets during a reconnect pause.
        *last_target = None;
    }
    let _ = events.send(DeviceEvent::Connected {
        kind: protocol.describe(),
    });
    let mut log = WarnLimiter::default();
    let mut io = Io {
        link,
        events,
        control,
        started,
        log: &mut log,
        access,
        grant: grant(access),
    };
    if let Some(cmd) = *last_target {
        let out = protocol.on_command(cmd, started.elapsed());
        io.apply(&mut protocol, out).await;
    }

    let mut tick = pin!(timer.sleep(TICK));
    let mut last_check = Instant::now();
    loop {
        let next = select(stream.next(), tick.as_mut()).await;
        let current = grant(access);
        if current != io.grant {
            // Forget pending commands, busy retries and late indications
            // from the previous grant. Keep the notification stream open.
            protocol = TrainerProtocol::new(&available, features);
            io.grant = current;
            *last_target = None;
            loop {
                match commands.try_recv() {
                    Ok(DeviceCommand::Shutdown) | Err(TryRecvError::Disconnected) => {
                        return Ok(RunEnd::Shutdown);
                    }
                    Ok(_) => {}
                    Err(TryRecvError::Empty) => break,
                }
            }
        }
        match next {
            Either::Left((n, _)) => match n {
                Some((c, value)) => {
                    if c == control {
                        tracing::debug!(?value, "control point response");
                    }
                    // The shared protocol normally asks for control again.
                    // A guarded trainer must instead wait for a fresh tap.
                    if let Some(a) = access
                        && control == uuids::FITNESS_MACHINE_CONTROL_POINT
                        && a.revoke_if_lost(c, &value)
                    {
                        continue;
                    }
                    let out = protocol.on_notification(c, &value, started.elapsed());
                    io.apply(&mut protocol, out).await;
                }
                None => return Ok(RunEnd::Disconnected),
            },
            Either::Right(((), _)) => {
                tick.set(timer.sleep(TICK));
                loop {
                    match commands.try_recv() {
                        Ok(DeviceCommand::Shutdown) | Err(TryRecvError::Disconnected) => {
                            return Ok(RunEnd::Shutdown);
                        }
                        Ok(_) if io.grant.is_none() => continue,
                        Ok(cmd) => {
                            if is_target(cmd) {
                                *last_target = Some(cmd);
                            }
                            let out = protocol.on_command(cmd, started.elapsed());
                            io.apply(&mut protocol, out).await;
                        }
                        Err(TryRecvError::Empty) => break,
                    }
                }
                let out = protocol.on_tick(started.elapsed());
                io.apply(&mut protocol, out).await;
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

fn is_target(cmd: DeviceCommand) -> bool {
    matches!(
        cmd,
        DeviceCommand::SetSimulation(_) | DeviceCommand::SetTargetPower(_)
    )
}

/// Connects (`connect`), runs, and after a disconnect or a failed attempt
/// reports [`DeviceEvent::Disconnected`], waits `reconnect_delay` (still
/// taking commands: shutdown, and the latest SIM / ERG target, which the
/// next run applies) and connects again – until shutdown or until the app
/// is gone. `name` is for the log.
pub async fn supervise<L, C, F, T>(
    mut connect: C,
    commands: &Receiver<DeviceCommand>,
    events: &Sender<DeviceEvent>,
    timer: &T,
    reconnect_delay: Duration,
    name: &str,
) -> RunEnd
where
    L: GattLink,
    C: FnMut() -> F,
    F: Future<Output = Result<L, DeviceError>>,
    T: Timer,
{
    let started = Instant::now();
    let mut last_target = None;
    loop {
        let attempt = match connect().await {
            Ok(link) => run(&link, commands, events, started, &mut last_target, timer).await,
            Err(e) => Err(e),
        };
        match attempt {
            Ok(RunEnd::Shutdown) => return RunEnd::Shutdown,
            Ok(RunEnd::Disconnected) => tracing::warn!(device = %name, "disconnected"),
            Err(e) => {
                tracing::warn!(device = %name, "{e}");
                let _ = events.send(DeviceEvent::Failed {
                    reason: crate::FailReason::of(&e),
                });
            }
        }
        if events.send(DeviceEvent::Disconnected).is_err() {
            return RunEnd::Shutdown; // app gone
        }
        let mut waited = Duration::ZERO;
        while waited < reconnect_delay {
            let step = POLL.min(reconnect_delay - waited);
            timer.sleep(step).await;
            waited += step;
            loop {
                match commands.try_recv() {
                    Ok(DeviceCommand::Shutdown) | Err(TryRecvError::Disconnected) => {
                        return RunEnd::Shutdown;
                    }
                    Ok(cmd) if is_target(cmd) => last_target = Some(cmd),
                    Ok(_) => {}
                    Err(TryRecvError::Empty) => break,
                }
            }
        }
    }
}

/// How long a repeated warning stays quiet after it was logged.
pub const WARN_EVERY: Duration = Duration::from_secs(10);

/// Logs each distinct warning at most once per [`WARN_EVERY`]; the next
/// line says how many were left out.
#[derive(Debug, Default)]
pub struct WarnLimiter {
    seen: std::collections::HashMap<String, (Duration, u32)>,
}

impl WarnLimiter {
    /// The line to log for `msg` at `now`, or `None` while it is quiet.
    pub fn admit(&mut self, msg: &str, now: Duration) -> Option<String> {
        match self.seen.get_mut(msg) {
            Some((at, quiet)) if now.saturating_sub(*at) < WARN_EVERY => {
                *quiet += 1;
                None
            }
            Some((at, quiet)) => {
                let line = if *quiet > 0 {
                    format!(
                        "{msg} ({quiet} more in the last {} s)",
                        WARN_EVERY.as_secs()
                    )
                } else {
                    msg.to_owned()
                };
                *at = now;
                *quiet = 0;
                Some(line)
            }
            None => {
                self.seen.insert(msg.to_owned(), (now, 0));
                Some(msg.to_owned())
            }
        }
    }
}

/// Unguarded links retain their usual control and replay behaviour.
fn grant(access: Option<&TrainerAccess>) -> Option<u32> {
    match access {
        None => Some(0),
        Some(a) => a.status().filter(|s| s.allowed).map(|s| s.token),
    }
}

/// What [`run`] moves the protocol's output through.
struct Io<'a, L> {
    link: &'a L,
    events: &'a Sender<DeviceEvent>,
    control: u16,
    started: Instant,
    log: &'a mut WarnLimiter,
    access: Option<&'a TrainerAccess>,
    grant: Option<u32>,
}

impl<L: GattLink> Io<'_, L> {
    /// Logs, forwards events and writes the control requests one at a
    /// time, telling the protocol how each write ended (which may release
    /// the next).
    async fn apply(&mut self, protocol: &mut TrainerProtocol, mut out: Output) {
        loop {
            let now = self.started.elapsed();
            for w in std::mem::take(&mut out.warnings) {
                if let Some(line) = self.log.admit(&w, now) {
                    tracing::warn!("{line}");
                }
            }
            for e in std::mem::take(&mut out.events) {
                if matches!(e, DeviceEvent::Power { .. })
                    && let Some(a) = self.access
                {
                    a.power(Instant::now());
                }
                // The app may already be gone during shutdown; nothing to do then.
                let _ = self.events.send(e);
            }
            if let Some(a) = self.access
                && protocol.control_state() == ControlState::Refused
            {
                a.refused();
            }
            let writes = std::mem::take(&mut out.control_writes);
            if writes.is_empty() {
                return;
            }
            for value in writes {
                // A write can finish after the page was hidden or the
                // link dropped. Recheck before every follow-up write.
                if self.grant.is_none() || self.grant != grant(self.access) {
                    return;
                }
                tracing::debug!(?value, "control point write");
                let result = self.link.write(self.control, &value).await;
                if let Err(e) = &result
                    && !is_busy(e)
                    && let Some(a) = self.access
                {
                    a.refused();
                }
                let next = protocol.on_write_result(
                    &value,
                    result.as_ref().map(|_| ()),
                    self.started.elapsed(),
                );
                out.warnings.extend(next.warnings);
                out.events.extend(next.events);
                out.control_writes.extend(next.control_writes);
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod mock {
    //! A scripted FTMS trainer for tests.

    use std::cell::{Cell, RefCell};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

    use super::*;

    type Notification = (u16, Vec<u8>);

    pub struct MockTrainer {
        pub available: Vec<u16>,
        pub features: Vec<u8>,
        /// Answer control point writes with success indications.
        pub auto_respond: bool,
        pub writes: RefCell<Vec<(u16, Vec<u8>)>>,
        pub subscribed: RefCell<Vec<u16>>,
        tx: UnboundedSender<Notification>,
        rx: RefCell<Option<UnboundedReceiver<Notification>>>,
        pub connected: Arc<AtomicBool>,
        /// The trainer answers this long after a write (zero: at once);
        /// meanwhile it is busy and refuses another write.
        pub answer_delay: Duration,
        /// The next this many writes fail as busy ("In Progress").
        pub busy_writes: Cell<u32>,
        /// The next this many control writes get no answer.
        pub silent: Cell<u32>,
        /// Answer this request once with "control not permitted".
        pub not_permitted: Cell<Option<u8>>,
        /// Writes that came while the trainer still worked on one.
        pub overlaps: Cell<u32>,
        /// When each recorded write came.
        pub write_times: RefCell<Vec<Instant>>,
        busy: Arc<AtomicBool>,
    }

    impl MockTrainer {
        pub fn ftms() -> Self {
            let (tx, rx) = unbounded();
            let mut features = ((1u32 << 1) | (1 << 14)).to_le_bytes().to_vec();
            features.extend(((1u32 << 3) | (1 << 13)).to_le_bytes());
            Self {
                available: vec![
                    uuids::FITNESS_MACHINE_FEATURE,
                    uuids::INDOOR_BIKE_DATA,
                    uuids::FITNESS_MACHINE_CONTROL_POINT,
                ],
                features,
                auto_respond: true,
                writes: RefCell::new(Vec::new()),
                subscribed: RefCell::new(Vec::new()),
                tx,
                rx: RefCell::new(Some(rx)),
                connected: Arc::new(AtomicBool::new(true)),
                answer_delay: Duration::ZERO,
                busy_writes: Cell::new(0),
                silent: Cell::new(0),
                not_permitted: Cell::new(None),
                overlaps: Cell::new(0),
                write_times: RefCell::new(Vec::new()),
                busy: Arc::new(AtomicBool::new(false)),
            }
        }

        /// An older Wahoo KICKR: Cycling Power plus Wahoo's control point, no FTMS.
        pub fn wahoo_kickr() -> Self {
            Self {
                available: vec![
                    uuids::CYCLING_POWER_MEASUREMENT,
                    uuids::WAHOO_TRAINER_CONTROL,
                ],
                features: Vec::new(),
                ..Self::ftms()
            }
        }

        /// A sender to inject notifications from the test.
        pub fn notifier(&self) -> UnboundedSender<Notification> {
            self.tx.clone()
        }
    }

    impl GattLink for MockTrainer {
        fn characteristics(&self) -> Vec<u16> {
            self.available.clone()
        }
        async fn read(&self, c: u16) -> Result<Vec<u8>, DeviceError> {
            if c == uuids::FITNESS_MACHINE_FEATURE {
                Ok(self.features.clone())
            } else {
                Err(DeviceError::Bluetooth(format!("cannot read 0x{c:04x}")))
            }
        }
        async fn write(&self, c: u16, value: &[u8]) -> Result<(), DeviceError> {
            let in_progress = || Err(DeviceError::Bluetooth("In Progress".into()));
            if self.busy_writes.get() > 0 {
                self.busy_writes.set(self.busy_writes.get() - 1);
                return in_progress();
            }
            if self.busy.load(Ordering::SeqCst) {
                self.overlaps.set(self.overlaps.get() + 1);
                return in_progress();
            }
            self.writes.borrow_mut().push((c, value.to_vec()));
            self.write_times.borrow_mut().push(Instant::now());
            if !self.auto_respond {
                return Ok(());
            }
            if self.silent.get() > 0 {
                self.silent.set(self.silent.get() - 1);
                return Ok(());
            }
            let result = if self.not_permitted.get() == Some(value[0]) {
                self.not_permitted.set(None);
                0x05
            } else {
                0x01
            };
            let answer = match c {
                uuids::FITNESS_MACHINE_CONTROL_POINT => vec![0x80, value[0], result],
                uuids::WAHOO_TRAINER_CONTROL => vec![0x01, value[0], result],
                _ => return Ok(()),
            };
            if self.answer_delay.is_zero() {
                let _ = self.tx.unbounded_send((c, answer));
            } else {
                self.busy.store(true, Ordering::SeqCst);
                let (tx, busy, delay) = (self.tx.clone(), self.busy.clone(), self.answer_delay);
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    busy.store(false, Ordering::SeqCst);
                    let _ = tx.unbounded_send((c, answer));
                });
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
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;

    use std::cell::RefCell;

    use super::mock::MockTrainer;
    use super::*;
    use crate::SimulationParameters;

    fn sim(grade: f64) -> DeviceCommand {
        DeviceCommand::SetSimulation(SimulationParameters {
            grade,
            wind_speed_mps: 0.0,
            crr: 0.004,
            cw_kg_per_m: 0.2,
            mass_kg: 83.0,
            wind_grade: grade,
        })
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
    }

    /// Device backend with a mock BLE peripheral ↔ app (spec §14, Phase 2).
    #[test]
    fn mock_trainer_end_to_end() {
        let trainer = MockTrainer::ftms();
        let notify = trainer.notifier();
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let mut last = None;
        cmd_tx.send(sim(0.04)).unwrap();
        let end = rt().block_on(async {
            let run = run(
                &trainer,
                &cmd_rx,
                &ev_tx,
                Instant::now(),
                &mut last,
                &TokioTimer,
            );
            let script = async {
                tokio::time::sleep(Duration::from_millis(250)).await;
                // 250 W at 90 rpm.
                notify
                    .unbounded_send((
                        uuids::INDOOR_BIKE_DATA,
                        vec![0x44, 0x00, 0, 0, 0xB4, 0, 0xFA, 0],
                    ))
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(250)).await;
                cmd_tx.send(DeviceCommand::SetTargetPower(180.0)).unwrap();
                tokio::time::sleep(Duration::from_millis(250)).await;
                cmd_tx.send(DeviceCommand::Shutdown).unwrap();
            };
            let (end, ()) = tokio::join!(run, script);
            end
        });
        assert_eq!(end.unwrap(), RunEnd::Shutdown);
        assert_eq!(
            *trainer.subscribed.borrow(),
            vec![
                uuids::INDOOR_BIKE_DATA,
                uuids::FITNESS_MACHINE_CONTROL_POINT
            ]
        );
        let writes: Vec<Vec<u8>> = trainer
            .writes
            .borrow()
            .iter()
            .map(|w| w.1.clone())
            .collect();
        assert_eq!(writes[0], vec![0x00]); // request control
        assert_eq!(writes[1], vec![0x07]); // start
        assert_eq!(writes[2][0], 0x11); // SIM 4 %
        assert_eq!(writes[3], vec![0x05, 0xB4, 0x00]); // ERG 180 W
        assert!(
            trainer
                .writes
                .borrow()
                .iter()
                .all(|w| w.0 == uuids::FITNESS_MACHINE_CONTROL_POINT)
        );
        let events: Vec<_> = ev_rx.try_iter().collect();
        assert!(matches!(
            events[..],
            [
                DeviceEvent::Connected { kind: "smart trainer (FTMS)" },
                DeviceEvent::Power { watts, cadence_rpm: Some(c), .. }
            ] if watts == 250.0 && c == 90.0
        ));
        assert_eq!(last, Some(DeviceCommand::SetTargetPower(180.0)));
    }

    #[test]
    fn disconnect_ends_the_run_and_last_target_is_reapplied() {
        let trainer = MockTrainer::ftms();
        let connected = trainer.connected.clone();
        let (_cmd_tx, cmd_rx) = mpsc::channel::<DeviceCommand>();
        let (ev_tx, _ev_rx) = mpsc::channel();
        let mut last = Some(sim(0.02));
        let end = rt().block_on(async {
            let run = run(
                &trainer,
                &cmd_rx,
                &ev_tx,
                Instant::now(),
                &mut last,
                &TokioTimer,
            );
            let script = async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                connected.store(false, Ordering::SeqCst);
            };
            let (end, ()) = tokio::join!(run, script);
            end
        });
        assert_eq!(end.unwrap(), RunEnd::Disconnected);
        // The remembered SIM target was sent again after (re)connecting.
        let writes: Vec<u8> = trainer.writes.borrow().iter().map(|w| w.1[0]).collect();
        assert_eq!(writes, vec![0x00, 0x07, 0x11]);
    }

    #[test]
    fn dropped_command_sender_shuts_down() {
        let trainer = MockTrainer::ftms();
        let (cmd_tx, cmd_rx) = mpsc::channel::<DeviceCommand>();
        drop(cmd_tx);
        let (ev_tx, _ev_rx) = mpsc::channel();
        let end = rt().block_on(run(
            &trainer,
            &cmd_rx,
            &ev_tx,
            Instant::now(),
            &mut None,
            &TokioTimer,
        ));
        assert_eq!(end.unwrap(), RunEnd::Shutdown);
    }

    /// The Wahoo control path end to end against a mock KICKR (no FTMS).
    #[test]
    fn mock_wahoo_kickr_end_to_end() {
        let trainer = MockTrainer::wahoo_kickr();
        let notify = trainer.notifier();
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        cmd_tx.send(sim(0.03)).unwrap();
        let mut last = None;
        let end = rt().block_on(async {
            let run = run(
                &trainer,
                &cmd_rx,
                &ev_tx,
                Instant::now(),
                &mut last,
                &TokioTimer,
            );
            let script = async {
                tokio::time::sleep(Duration::from_millis(250)).await;
                // 180 W from the Cycling Power service.
                notify
                    .unbounded_send((uuids::CYCLING_POWER_MEASUREMENT, vec![0, 0, 0xB4, 0]))
                    .unwrap();
                cmd_tx.send(DeviceCommand::SetTargetPower(150.0)).unwrap();
                tokio::time::sleep(Duration::from_millis(250)).await;
                cmd_tx.send(DeviceCommand::Shutdown).unwrap();
            };
            let (end, ()) = tokio::join!(run, script);
            end
        });
        assert_eq!(end.unwrap(), RunEnd::Shutdown);
        let writes = trainer.writes.borrow();
        assert!(writes.iter().all(|w| w.0 == uuids::WAHOO_TRAINER_CONTROL));
        let ops: Vec<u8> = writes.iter().map(|w| w.1[0]).collect();
        assert_eq!(ops, vec![0x20, 0x43, 0x46, 0x42]);
        let events: Vec<_> = ev_rx.try_iter().collect();
        assert!(matches!(
            events[..],
            [
                DeviceEvent::Connected { kind: "smart trainer (Wahoo control)" },
                DeviceEvent::Power { watts, .. }
            ] if watts == 180.0
        ));
    }

    /// The reconnect loop: a failed attempt and a drop each report
    /// `Disconnected`; the target set while away is applied on the next
    /// connection; shutdown during the pause ends it.
    #[test]
    fn supervise_reconnects_and_reapplies_the_latest_target() {
        use std::cell::Cell;
        let attempts = Cell::new(0);
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        cmd_tx.send(sim(0.02)).unwrap();
        let end = rt().block_on(async {
            let connect = || {
                attempts.set(attempts.get() + 1);
                let n = attempts.get();
                async move {
                    match n {
                        // The first attempt fails (out of range).
                        1 => Err(DeviceError::Bluetooth("not found".into())),
                        _ => Ok(Shared(MockTrainer::ftms())),
                    }
                }
            };
            let sup = supervise(
                connect,
                &cmd_rx,
                &ev_tx,
                &TokioTimer,
                Duration::from_millis(500),
                "mock",
            );
            let script = async {
                // Attempt 2 connects at 0.5 s; it drops at 0.8 s, which its
                // connection check sees at ≈ 1.5 s; the pause ends at ≈ 2 s.
                tokio::time::sleep(Duration::from_millis(800)).await;
                DROP.with(|d| d.set(true));
                // While away: ERG 160 W.
                tokio::time::sleep(Duration::from_millis(950)).await;
                cmd_tx.send(DeviceCommand::SetTargetPower(160.0)).unwrap();
                tokio::time::sleep(Duration::from_millis(750)).await;
                cmd_tx.send(DeviceCommand::Shutdown).unwrap();
            };
            let (end, ()) = tokio::join!(sup, script);
            end
        });
        assert_eq!(end, RunEnd::Shutdown);
        assert!(attempts.get() >= 3, "{}", attempts.get());
        let events: Vec<_> = ev_rx.try_iter().collect();
        let kinds: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                DeviceEvent::Connected { .. } => Some("connected"),
                DeviceEvent::Disconnected => Some("disconnected"),
                _ => None,
            })
            .collect();
        assert_eq!(
            kinds[..4],
            ["disconnected", "connected", "disconnected", "connected"],
            "{events:?}"
        );
        // The failed attempt says why, before its `Disconnected` (the
        // menu's status line); a drop is no failure.
        assert_eq!(
            events[0],
            DeviceEvent::Failed {
                reason: crate::FailReason::Connect
            }
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, DeviceEvent::Failed { .. }))
                .count(),
            1
        );
        // Every connection's writes: control, start, the latest target.
        let writes = WRITES.with(|w| w.borrow().clone());
        assert_eq!(writes[0], vec![0x00]);
        assert_eq!(writes[1], vec![0x07]);
        assert_eq!(writes[2][0], 0x11); // SIM 2 %
        // After the reconnect: control again, start, ERG 160 W.
        assert_eq!(writes[3], vec![0x00]);
        assert_eq!(writes[4], vec![0x07]);
        assert_eq!(writes[5], vec![0x05, 0xA0, 0x00]);
    }

    /// Runs `trainer` with `script` (which sends commands and ends with
    /// a shutdown); returns the control-point writes.
    fn ride<F: Future<Output = ()>>(
        trainer: &MockTrainer,
        cmd_rx: &mpsc::Receiver<DeviceCommand>,
        script: F,
    ) -> Vec<Vec<u8>> {
        let (ev_tx, _ev_rx) = mpsc::channel();
        let mut last = None;
        let end = rt().block_on(async {
            let run = run(
                trainer,
                cmd_rx,
                &ev_tx,
                Instant::now(),
                &mut last,
                &TokioTimer,
            );
            let (end, ()) = tokio::join!(run, script);
            end
        });
        assert_eq!(end.unwrap(), RunEnd::Shutdown);
        trainer
            .writes
            .borrow()
            .iter()
            .map(|w| w.1.clone())
            .collect()
    }

    fn grade_of(w: &[u8]) -> f64 {
        f64::from(i16::from_le_bytes([w[3], w[4]])) / 10_000.0
    }

    /// The recorded failure (spec 3.4 *Trainer control writes*): a trainer slower than the
    /// gradient updates. No write overlaps the trainer's work, gradients
    /// coalesce to the newest, the order of the control requests holds.
    #[test]
    fn slow_trainer_gets_one_write_at_a_time_and_the_newest_gradient() {
        let mut trainer = MockTrainer::ftms();
        trainer.answer_delay = Duration::from_millis(400);
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let writes = ride(&trainer, &cmd_rx, async {
            // A gradient every 50 ms for 2 s (the client sends ≤ 2 / s;
            // this is the worst case).
            for i in 1..=40 {
                cmd_tx.send(sim(0.001 * f64::from(i))).unwrap();
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            tokio::time::sleep(Duration::from_millis(1200)).await;
            cmd_tx.send(DeviceCommand::Shutdown).unwrap();
        });
        assert_eq!(trainer.overlaps.get(), 0, "{writes:?}");
        assert_eq!(writes[0], vec![0x00]);
        assert_eq!(writes[1], vec![0x07]);
        assert!(writes[2..].iter().all(|w| w[0] == 0x11));
        // 400 ms per answer: about 3.2 s / 0.4 s, far fewer than 40.
        assert!(writes.len() <= 10, "{}", writes.len());
        // The last one written is the newest gradient: 4 %.
        assert!((grade_of(writes.last().unwrap()) - 0.04).abs() < 1e-9);
        // Gradients never go backwards (newer replaces older).
        let grades: Vec<f64> = writes[2..].iter().map(|w| grade_of(w)).collect();
        assert!(grades.windows(2).all(|g| g[0] < g[1]), "{grades:?}");
        // At least one answer time between two writes.
        let times = trainer.write_times.borrow();
        assert!(
            times
                .windows(2)
                .all(|t| t[1] - t[0] >= Duration::from_millis(390)),
            "{times:?}"
        );
    }

    /// The stack says "In Progress" once: the write is retried after the
    /// backoff and goes through.
    #[test]
    fn busy_write_is_retried() {
        let trainer = MockTrainer::ftms();
        let (cmd_tx, cmd_rx) = mpsc::channel();
        cmd_tx.send(sim(0.02)).unwrap();
        let writes = ride(&trainer, &cmd_rx, async {
            tokio::time::sleep(Duration::from_millis(400)).await;
            trainer.busy_writes.set(1);
            cmd_tx.send(sim(0.03)).unwrap();
            tokio::time::sleep(Duration::from_millis(800)).await;
            cmd_tx.send(DeviceCommand::Shutdown).unwrap();
        });
        let ops: Vec<u8> = writes.iter().map(|w| w[0]).collect();
        assert_eq!(ops, vec![0x00, 0x07, 0x11, 0x11]);
        assert!((grade_of(&writes[3]) - 0.03).abs() < 1e-9);
    }

    /// A write the trainer never answers holds the next one back only for
    /// WRITE_TIMEOUT, then the newest target goes.
    #[test]
    fn unanswered_write_does_not_block_forever() {
        let trainer = MockTrainer::ftms();
        let (cmd_tx, cmd_rx) = mpsc::channel();
        cmd_tx.send(sim(0.02)).unwrap();
        let writes = ride(&trainer, &cmd_rx, async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            trainer.silent.set(1);
            cmd_tx.send(sim(0.03)).unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            cmd_tx.send(sim(0.04)).unwrap();
            cmd_tx.send(sim(0.05)).unwrap();
            tokio::time::sleep(Duration::from_millis(1800)).await;
            cmd_tx.send(DeviceCommand::Shutdown).unwrap();
        });
        let grades: Vec<f64> = writes[2..].iter().map(|w| grade_of(w)).collect();
        assert_eq!(grades.len(), 3, "{grades:?}");
        assert!((grades[1] - 0.03).abs() < 1e-9); // unanswered
        assert!((grades[2] - 0.05).abs() < 1e-9); // the newest after the wait
        let times = trainer.write_times.borrow();
        let wait = times[4] - times[3];
        assert!(wait >= crate::ble::protocol::WRITE_TIMEOUT, "{wait:?}");
        assert!(wait < Duration::from_millis(1800), "{wait:?}");
    }

    /// "Control not permitted" (0x05) for a target: control is asked for
    /// again, the trainer started, and the latest target sent.
    #[test]
    fn control_not_permitted_requests_control_again() {
        let trainer = MockTrainer::ftms();
        trainer.not_permitted.set(Some(0x11));
        let (cmd_tx, cmd_rx) = mpsc::channel();
        cmd_tx.send(sim(0.02)).unwrap();
        let writes = ride(&trainer, &cmd_rx, async {
            tokio::time::sleep(Duration::from_millis(700)).await;
            cmd_tx.send(DeviceCommand::Shutdown).unwrap();
        });
        let ops: Vec<u8> = writes.iter().map(|w| w[0]).collect();
        assert_eq!(ops, vec![0x00, 0x07, 0x11, 0x00, 0x07, 0x11]);
        assert!((grade_of(&writes[5]) - 0.02).abs() < 1e-9);
    }

    /// Repeated warnings are logged once per WARN_EVERY, with the count
    /// of the quiet ones on the next line.
    #[test]
    fn repeated_warnings_are_limited() {
        let mut log = WarnLimiter::default();
        let t = Duration::from_secs_f64;
        assert_eq!(log.admit("busy", t(0.0)).as_deref(), Some("busy"));
        assert_eq!(log.admit("busy", t(1.0)), None);
        assert_eq!(log.admit("busy", t(2.0)), None);
        assert_eq!(log.admit("other", t(2.0)).as_deref(), Some("other"));
        assert_eq!(
            log.admit("busy", t(10.0)).as_deref(),
            Some("busy (2 more in the last 10 s)")
        );
        assert_eq!(log.admit("busy", t(21.0)).as_deref(), Some("busy"));
    }

    thread_local! {
        static DROP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static WRITES: RefCell<Vec<Vec<u8>>> = const { RefCell::new(Vec::new()) };
    }

    /// A mock trainer that records its writes in [`WRITES`] and drops
    /// when [`DROP`] is set (once).
    struct Shared(MockTrainer);

    impl GattLink for Shared {
        fn characteristics(&self) -> Vec<u16> {
            self.0.characteristics()
        }
        async fn read(&self, c: u16) -> Result<Vec<u8>, DeviceError> {
            self.0.read(c).await
        }
        async fn write(&self, c: u16, value: &[u8]) -> Result<(), DeviceError> {
            WRITES.with(|w| w.borrow_mut().push(value.to_vec()));
            self.0.write(c, value).await
        }
        async fn subscribe(&self, c: u16) -> Result<(), DeviceError> {
            self.0.subscribe(c).await
        }
        async fn notifications(&self) -> Result<Notifications, DeviceError> {
            self.0.notifications().await
        }
        async fn is_connected(&self) -> bool {
            !DROP.with(|d| d.replace(false))
        }
    }
}
