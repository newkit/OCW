//! Devices of the browser app (spec §14 Phase 10 B4), without Bevy: the
//! Web Bluetooth trainers and sensors the rider connected (their
//! `DeviceHandle`s – the backends run the shared `ocw-devices` protocol on
//! the page's event loop, `browser_devices` starts them), the virtual
//! trainer as the fallback, the remembered devices of this origin, and the
//! SIM / ERG control with workouts – the same `TrainerControl` and
//! `WorkoutSession` as the desktop.
//!
//! Rules (as on the desktop, `apps/desktop/src/devices.rs`):
//! - Power comes from the virtual trainer until a trainer or power meter
//!   is connected; from then on only from the devices (while one
//!   reconnects the rider gets no power, as on the desktop). Forgetting the
//!   last power device brings the virtual trainer back. A heart-rate strap
//!   alone keeps the virtual power.
//! - Every SIM / ERG command goes to every device (each ignores what it
//!   does not support) and to the virtual trainer (ERG: it reports the
//!   target).
//! - Browsers without a Bluetooth chooser keep virtual power. On WebKit
//!   each trainer connection starts read-only.
//! - ANT+ sensors (spec 14 Phase 17 A5) come through the page's stick over
//!   WebUSB (`crate::ant`): found by *Find ANT+ sensors*
//!   ([`WebDevices::start_ant_scan`]), connected by id, then devices like
//!   the Bluetooth ones (an ANT+ power meter replaces the virtual trainer).
//! - A device is remembered (this origin's `localStorage`) once it
//!   connected, as the desktop writes `devices.toml` then (spec §3.2.1
//!   *Devices*); [`WebDevices::menu_info`] fills the shared Devices page.
//! - Settings → Devices → Heart rate (spec 3.4.2): one paired strap
//!   ([`WebDevices::pair_hr`]: from the chooser, `hr.pair bluetooth`, or an
//!   ANT+ one by id), kept in this site's storage (`ocw.hr`,
//!   [`HrPairing`]) with *Reconnect at start*; while it runs only its heart
//!   rate counts (not a trainer's), as on the desktop.

use ocw_client::client::ClientCore;
use ocw_client::menu::devices::{AntInfo, BridgeInfo, DevicesInfo, Entry, Link, Role, Scan};
use ocw_client::menu::heart_rate::{HrInfo, HrLive, HrPairing};
use ocw_client::trainer::{TrainerControl, TrainerMode};
use ocw_client::workout::WorkoutSession;
use ocw_core::RiderProfile;
use ocw_devices::ble::runner::{STALE_AFTER, TrainerAccess};
use ocw_devices::ble::web::{DeviceKind, Remembered, RememberedDevice};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use ocw_devices::ble::FoundDevice;
use ocw_devices::{DeviceCommand, DeviceEvent, DeviceHandle};

/// A search for ANT+ sensors through the page's stick.
struct AntScan {
    found: Mutex<Receiver<FoundDevice>>,
    until_s: f64,
}

/// What the browser offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bluetooth {
    /// Not known yet (the check is asynchronous).
    Unknown,
    /// There is no usable Bluetooth chooser in this context.
    Missing,
    /// Advisory only. A chooser may still work when `getAvailability()` is false.
    NoAdapter,
    Available,
}

/// The message for browsers without Web Bluetooth (the page overlay and
/// the console show it).
pub const NO_WEB_BLUETOOTH: &str = "No Web Bluetooth here. Ride with virtual power (↑ / ↓) or the desktop sensor bridge. Use Chrome or Edge, or open Devices in Safari for extension setup.";
/// The message when the browser has Web Bluetooth but no adapter.
pub const NO_ADAPTER: &str = "Bluetooth may be off. Check the adapter or try the device chooser.";

/// A connection's state as the events tell it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    Connecting,
    /// Connected and subscribed: what the device is.
    Connected(&'static str),
    Reconnecting,
    /// The last attempt failed (why); the next one follows.
    Failed(&'static str),
}

impl LinkState {
    /// The shared Devices page's state.
    fn link(self) -> Link {
        match self {
            Self::Connecting => Link::Connecting,
            Self::Connected(k) => Link::Connected(k.into()),
            Self::Reconnecting => Link::Reconnecting,
            Self::Failed(why) => Link::Failed(why.into()),
        }
    }
}

/// One running Bluetooth device (its backend's channels; the receiver in a
/// mutex, so the session can be a Bevy resource).
pub struct Device {
    pub name: String,
    events: Mutex<Receiver<DeviceEvent>>,
    commands: Sender<DeviceCommand>,
    access: Option<Arc<TrainerAccess>>,
    pub kind: DeviceKind,
    /// The browser's id (per origin).
    pub id: String,
    pub state: LinkState,
    /// Last power (W) and heart rate (bpm) it reported.
    pub power_w: Option<f64>,
    power_at: Option<web_time::Instant>,
    cadence_rpm: Option<f64>,
    pub heart_rate_bpm: Option<f64>,
    /// Power samples so far.
    pub samples: u64,
    /// When it last sent a heart rate, when it started, its battery (%).
    hr_at: Option<web_time::Instant>,
    started: web_time::Instant,
    battery: Option<u8>,
}

impl Device {
    fn clear_readings(&mut self) {
        self.power_w = None;
        self.power_at = None;
        self.cadence_rpm = None;
        self.heart_rate_bpm = None;
        self.hr_at = None;
    }

    fn stop(&self) {
        if let Some(a) = &self.access {
            a.disconnect();
        }
        let _ = self.commands.send(DeviceCommand::Shutdown);
    }

    fn delivers_power(&self) -> bool {
        matches!(self.kind, DeviceKind::Trainer | DeviceKind::PowerMeter)
    }
}

/// The devices of the ride and the trainer control.
pub struct WebDevices {
    pub devices: Vec<Device>,
    pub remembered: Remembered,
    pub bluetooth: Bluetooth,
    pub trainer: TrainerControl,
    pub workout: WorkoutSession,
    pub ftp_w: f64,
    /// The last command sent to the devices (for the HUD and the test).
    pub last_command: Option<DeviceCommand>,
    /// SIM / ERG commands sent so far.
    pub commands_sent: u64,
    /// Lines for the console (connects, drops, workout steps).
    messages: Vec<String>,
    /// The Devices page's latest lines (connects, failures, drops).
    recent: DevicesInfo,
    /// The remembered devices changed (the page saves them).
    pub remembered_changed: bool,
    /// The sensor bridge as the Devices page shows it (spec 14 Phase 10,
    /// 10D.2; set by the page each frame).
    pub bridge_info: BridgeInfo,
    /// ANT+ over WebUSB as the Devices pages show it (spec 14 Phase 17 A5;
    /// set by the page each frame, `crate::ant::frame`).
    pub ant_info: Option<AntInfo>,
    /// The ANT+ sensors the last search found (newest last).
    pub ant_found: Vec<FoundDevice>,
    ant_scan: Option<AntScan>,
    /// An ANT+ search ran and ended (*Scan again*).
    ant_scanned: bool,
    /// The paired heart-rate sensor (this site's `ocw.hr`).
    pub hr: HrPairing,
    /// The pairing changed (the page saves it).
    pub hr_changed: bool,
    /// The next heart-rate strap from the chooser becomes the paired one
    /// (`hr.pair bluetooth`).
    pub pair_next_strap: bool,
    /// The device whose heart rate was used last (no strap paired: the
    /// first that sends).
    hr_from: Option<String>,
    // Drop any samples queued before a guarded page was suspended.
    paused: bool,
    lost_power: bool,
}

impl WebDevices {
    pub fn new(profile: RiderProfile, ftp_w: f64) -> Self {
        Self {
            devices: Vec::new(),
            remembered: Remembered::default(),
            bluetooth: Bluetooth::Unknown,
            trainer: TrainerControl::new(profile),
            workout: WorkoutSession::default(),
            ftp_w,
            last_command: None,
            commands_sent: 0,
            messages: Vec::new(),
            recent: DevicesInfo::default(),
            remembered_changed: false,
            bridge_info: BridgeInfo::Client {
                code: None,
                state: String::new(),
                supported: true,
            },
            ant_info: None,
            ant_found: Vec::new(),
            ant_scan: None,
            ant_scanned: false,
            hr: HrPairing::default(),
            hr_changed: false,
            pair_next_strap: false,
            hr_from: None,
            paused: false,
            lost_power: false,
        }
    }

    /// Pairs the heart-rate sensor `id` (spec 3.4.2): it must run (the
    /// chooser's strap, or an ANT+ one connected by id); the other straps
    /// stop and are forgotten (one sensor at a time).
    pub fn pair_hr(&mut self, id: &str) -> Result<String, String> {
        let d = self
            .devices
            .iter()
            .find(|d| d.id == id)
            .ok_or_else(|| format!("{id} is not connected"))?;
        if d.kind != DeviceKind::HeartRate {
            return Err(format!("{} is not a heart-rate sensor", d.name));
        }
        let name = d.name.clone();
        let others: Vec<String> = self
            .devices
            .iter()
            .filter(|d| d.kind == DeviceKind::HeartRate && d.id != id)
            .map(|d| d.id.clone())
            .chain(
                self.remembered
                    .devices
                    .iter()
                    .filter(|r| r.kind == DeviceKind::HeartRate && r.id != id)
                    .map(|r| r.id.clone()),
            )
            .collect();
        for o in others {
            self.forget(&o);
        }
        self.hr.id = Some(id.to_owned());
        self.hr_changed = true;
        self.hr_from = Some(id.to_owned());
        let line =
            format!("{name} is the heart-rate sensor (kept in this browser); check its heart rate");
        self.recent.push_message(line.clone());
        Ok(line)
    }

    /// `hr.forget`: the paired sensor disconnects and is forgotten.
    pub fn forget_hr(&mut self) -> Result<String, String> {
        let id = self.hr.id.clone().ok_or("no heart-rate sensor is paired")?;
        let name = self
            .devices
            .iter()
            .find(|d| d.id == id)
            .map(|d| d.name.clone())
            .or_else(|| {
                self.remembered
                    .devices
                    .iter()
                    .find(|d| d.id == id)
                    .map(|d| d.name.clone())
            })
            .unwrap_or_else(|| id.clone());
        self.forget(&id);
        self.hr.id = None;
        self.hr_changed = true;
        self.hr_from = None;
        let line = format!("forgot the heart-rate sensor {name}");
        self.recent.push_message(line.clone());
        Ok(line)
    }

    /// `hr.reconnect on|off`.
    pub fn set_hr_reconnect(&mut self, on: bool) -> String {
        self.hr.reconnect = on;
        self.hr_changed = true;
        let line = format!(
            "the heart-rate sensor {} at the start",
            if on {
                "reconnects"
            } else {
                "does not reconnect"
            }
        );
        self.recent.push_message(line.clone());
        line
    }

    /// Whether a remembered device connects at the start (the paired
    /// strap not while *Reconnect at start* is off).
    pub fn reconnects_at_start(&self, id: &str) -> bool {
        self.hr.reconnect || self.hr.id.as_deref() != Some(id)
    }

    /// The device whose heart rate counts now: the paired strap while it
    /// runs, else the first that sent one (the desktop's rule).
    fn hr_source(&self) -> Option<String> {
        let runs = |id: &str| self.devices.iter().any(|d| d.id == id);
        match &self.hr.id {
            Some(p) if runs(p) => Some(p.clone()),
            _ => self.hr_from.clone().filter(|f| runs(f)),
        }
    }

    /// A line for the console and the Devices page (from the page side).
    pub fn say_line(&mut self, line: String) {
        Self::say(&mut self.messages, &mut self.recent, line);
    }

    /// A search for ANT+ sensors started (its finds on `found`).
    pub fn start_ant_scan(
        &mut self,
        found: Receiver<FoundDevice>,
        now_s: f64,
        seconds: f64,
    ) -> String {
        self.ant_found.clear();
        self.ant_scan = Some(AntScan {
            found: Mutex::new(found),
            until_s: now_s + seconds,
        });
        let line = format!("looking for ANT+ sensors for {seconds:.0} s ...");
        self.recent.push_message(line.clone());
        line
    }

    /// The search was stopped.
    pub fn end_ant_scan(&mut self) {
        self.ant_scan = None;
        self.ant_scanned = true;
    }

    pub fn ant_scanning(&self) -> bool {
        self.ant_scan.is_some()
    }

    /// Seconds the search still runs.
    pub fn ant_scan_left(&self, now_s: f64) -> Option<u32> {
        self.ant_scan
            .as_ref()
            .map(|s| (s.until_s - now_s).max(0.0).ceil() as u32)
    }

    /// The search's finds; its end says how many.
    pub fn poll_ant_scan(&mut self, now_s: f64) {
        let Some(scan) = &self.ant_scan else { return };
        let mut ended = now_s >= scan.until_s;
        let mut new = Vec::new();
        {
            let rx = scan.found.lock().expect("not poisoned");
            loop {
                match rx.try_recv() {
                    Ok(d) => new.push(d),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        ended = true;
                        break;
                    }
                }
            }
        }
        for d in new {
            let name = d.name.clone().unwrap_or_else(|| d.id.clone());
            let known = self.ant_found.iter().any(|f| f.id == d.id);
            ocw_devices::ble::merge_found(&mut self.ant_found, d);
            if !known {
                Self::say(
                    &mut self.messages,
                    &mut self.recent,
                    format!("found {name}"),
                );
            }
        }
        if ended {
            self.ant_scan = None;
            self.ant_scanned = true;
            let line = match self.ant_found.len() {
                0 => "no ANT+ sensors found (worn, awake, the key right?)".to_string(),
                n => format!("ANT+ search done: {n} found, choose one to connect it"),
            };
            Self::say(&mut self.messages, &mut self.recent, line);
        }
    }

    /// An ANT+ sensor's name: as found, remembered, else from its id.
    pub fn ant_name(&self, id: &str) -> String {
        self.ant_found
            .iter()
            .find(|f| f.id == id)
            .and_then(|f| f.name.clone())
            .or_else(|| {
                self.remembered
                    .devices
                    .iter()
                    .find(|d| d.id == id)
                    .map(|d| d.name.clone())
            })
            .or_else(|| ocw_devices::ant::AntDeviceId::parse(id).map(|d| d.name()))
            .unwrap_or_else(|| id.to_owned())
    }

    /// A line for the console and the Devices page.
    fn say(messages: &mut Vec<String>, recent: &mut DevicesInfo, line: String) {
        recent.push_message(line.clone());
        messages.push(line);
    }

    /// A started backend (`WebBluetoothBackend::start`) for `kind`; it is
    /// remembered for this origin once it connected. Returns the console
    /// line.
    pub fn add(&mut self, handle: DeviceHandle, kind: DeviceKind, id: String) -> String {
        self.add_with_access(handle, kind, id, None)
    }

    pub fn add_with_access(
        &mut self,
        handle: DeviceHandle,
        kind: DeviceKind,
        id: String,
        access: Option<Arc<TrainerAccess>>,
    ) -> String {
        let name = handle.name.clone();
        self.stop_matching(|d| d.id == id);
        // A guarded trainer must never start with a previous target.
        if access.is_none()
            && let Some(cmd) = self.last_command
        {
            let _ = handle.commands.send(cmd);
        }
        self.devices.push(Device {
            name: name.clone(),
            events: Mutex::new(handle.events),
            commands: handle.commands,
            access,
            kind,
            id: id.clone(),
            state: LinkState::Connecting,
            power_w: None,
            power_at: None,
            cadence_rpm: None,
            heart_rate_bpm: None,
            samples: 0,
            hr_at: None,
            started: web_time::Instant::now(),
            battery: None,
        });
        let mut line = format!("{name}: connecting ({})", kind.label());
        // The strap chosen for `hr.pair bluetooth`: the paired one.
        if kind == DeviceKind::HeartRate && std::mem::take(&mut self.pair_next_strap) {
            match self.pair_hr(&id) {
                Ok(l) => line = format!("{line}; {l}"),
                Err(e) => line = format!("{line}; not paired: {e}"),
            }
        }
        self.recent.push_message(line.clone());
        line
    }

    /// Whether a device of the browser (picked by hand, or from its list
    /// of permitted ones) stays on the connection it has. An unguarded one
    /// (Chromium) picked again while it does not answer, or as another
    /// kind, gets a new connection: that is how the rider restarts it.
    pub fn keeps_connection(&self, id: &str, kind: DeviceKind, manual: bool) -> bool {
        self.devices.iter().any(|d| {
            d.id == id
                && (!manual
                    || d.access.is_some()
                    || (d.kind == kind && matches!(d.state, LinkState::Connected(_))))
        })
    }

    /// Handle a manual choice of a device that may already be live.
    /// Reuse its listener. A trainer chosen as a meter loses control.
    pub fn select_browser_device(&mut self, id: &str, kind: DeviceKind) {
        for d in &mut self.devices {
            let Some(access) = &d.access else { continue };
            if d.id != id {
                if kind == DeviceKind::Trainer {
                    access.revoke();
                }
            } else if d.kind != kind
                && d.delivers_power()
                && matches!(kind, DeviceKind::PowerMeter | DeviceKind::Trainer)
            {
                access.select_trainer(kind == DeviceKind::Trainer);
                d.kind = kind;
                if self.remembered.kind_of(id).is_some() {
                    self.remembered.remember(RememberedDevice {
                        kind,
                        id: id.into(),
                        name: d.name.clone(),
                    });
                    self.remembered_changed = true;
                }
            }
        }
    }

    /// A hidden page may not have received disconnect events. Do not
    /// display old readings while waiting for the first new samples.
    pub fn clear_browser_readings(&mut self) {
        self.paused = true;
        for d in &mut self.devices {
            if d.access.is_some() {
                self.lost_power |= d.power_w.is_some();
                d.clear_readings();
            }
        }
    }

    /// Dropping the receiver also drops any final disconnect event. Let
    /// poll check for another power source, including a replacement's
    /// first reading, before it clears the old one.
    fn stop_matching(&mut self, matches: impl Fn(&Device) -> bool) -> usize {
        let before = self.devices.len();
        self.devices.retain(|d| {
            if !matches(d) {
                return true;
            }
            self.lost_power |= d.power_w.is_some();
            d.stop();
            false
        });
        before - self.devices.len()
    }

    /// The extension or site permission went away. Preserve the remembered
    /// IDs for a future grant, without touching the sensor bridge or USB.
    pub fn retain_browser_devices(&mut self, grants: &[String]) {
        self.stop_matching(|d| d.access.is_some() && !grants.contains(&d.id));
    }

    /// Stops and forgets devices by id or name (any case), or `all`.
    /// Returns how many were stopped or forgotten.
    pub fn forget(&mut self, which: &str) -> usize {
        let n = self.stop_matching(|d| {
            which == "all" || d.id == which || d.name.eq_ignore_ascii_case(which)
        });
        let forgotten = self.remembered.forget(which);
        self.remembered_changed |= forgotten > 0;
        n.max(forgotten)
    }

    /// Whether the virtual trainer gives the power (no trainer or power
    /// meter connected).
    pub fn uses_virtual(&self) -> bool {
        !self.devices.iter().any(Device::delivers_power)
    }

    /// Reads every device's events: the samples for the server (power
    /// events) in order; connects and drops go to the console.
    pub fn poll(&mut self, client: &mut ClientCore) -> Vec<Vec<u8>> {
        let mut samples = Vec::new();
        let mut lost_power = std::mem::take(&mut self.lost_power);
        let paused = std::mem::take(&mut self.paused);
        // One heart rate (spec 3.4.2): the paired strap's while it runs,
        // else the first device's that sends one.
        let mut hr_source = self.hr_source();
        for d in &mut self.devices {
            if d.access.is_some() {
                if d.power_at.is_some_and(|t| t.elapsed() >= STALE_AFTER) {
                    d.power_w = None;
                    d.cadence_rpm = None;
                    d.power_at = None;
                    lost_power = true;
                }
                if d.hr_at.is_some_and(|t| t.elapsed() >= STALE_AFTER) {
                    d.heart_rate_bpm = None;
                }
            }
            let events: Vec<DeviceEvent> =
                d.events.lock().expect("not poisoned").try_iter().collect();
            for event in events {
                match event {
                    DeviceEvent::Power { .. } | DeviceEvent::HeartRate { .. }
                        if paused && d.access.is_some() =>
                    {
                        continue;
                    }
                    DeviceEvent::Connected { kind } => {
                        d.state = LinkState::Connected(kind);
                        let mut line = format!("{}: connected ({kind})", d.name);
                        // The bridge is not a Bluetooth device: its code is
                        // kept by `crate::bridge`.
                        if d.id != crate::bridge::BRIDGE_ID
                            && self.remembered.kind_of(&d.id) != Some(d.kind)
                        {
                            self.remembered.remember(RememberedDevice {
                                kind: d.kind,
                                id: d.id.clone(),
                                name: d.name.clone(),
                            });
                            self.remembered_changed = true;
                            line.push_str(", remembered in this browser");
                        }
                        Self::say(&mut self.messages, &mut self.recent, line);
                    }
                    DeviceEvent::Disconnected => {
                        if matches!(d.state, LinkState::Connected(_)) {
                            Self::say(
                                &mut self.messages,
                                &mut self.recent,
                                format!("{}: disconnected, reconnecting", d.name),
                            );
                            d.state = LinkState::Reconnecting;
                        } else if d.state == LinkState::Connecting {
                            d.state = LinkState::Reconnecting;
                        }
                        d.clear_readings();
                        lost_power |= d.delivers_power();
                    }
                    DeviceEvent::Failed { reason } => {
                        if d.state != LinkState::Failed(reason.text()) {
                            Self::say(
                                &mut self.messages,
                                &mut self.recent,
                                format!("{}: {}; trying again", d.name, reason.text()),
                            );
                        }
                        d.state = LinkState::Failed(reason.text());
                        d.clear_readings();
                        lost_power |= d.delivers_power();
                    }
                    DeviceEvent::Power {
                        watts, cadence_rpm, ..
                    } => {
                        d.power_w = Some(watts);
                        d.power_at = Some(web_time::Instant::now());
                        d.cadence_rpm = cadence_rpm;
                        d.samples += 1;
                    }
                    DeviceEvent::HeartRate { bpm, .. } => {
                        if bpm > 0.0 {
                            d.heart_rate_bpm = Some(bpm);
                            d.hr_at = Some(web_time::Instant::now());
                        }
                        match &hr_source {
                            Some(src) if *src != d.id => continue,
                            Some(_) => {}
                            None => {
                                hr_source = Some(d.id.clone());
                                self.hr_from = hr_source.clone();
                            }
                        }
                    }
                    DeviceEvent::Info(ref i) => {
                        if i.battery_pct.is_some() {
                            d.battery = i.battery_pct;
                        }
                    }
                    // A steering plate (spec 3.4.3): its battery here, the
                    // angle to the client's steering.
                    DeviceEvent::Steerer(i) => {
                        if i.battery_pct.is_some() {
                            d.battery = i.battery_pct;
                        }
                    }
                    DeviceEvent::Steering { .. } => {}
                    // ANT+ sensors only (the desktop's): nothing here yet.
                    DeviceEvent::Cadence { .. }
                    | DeviceEvent::WheelSpeed { .. }
                    | DeviceEvent::Calibration(_) => {}
                }
                // Device power earns hearts, the virtual trainer's does
                // not (spec §14 Phase 4, 4E): the samples say which.
                if matches!(event, DeviceEvent::Power { .. }) {
                    client.set_virtual_device(false);
                }
                if let Some(s) = client.on_device_event(event) {
                    samples.push(s);
                }
            }
        }
        // The trainer or power meter is gone and no other one sends: its
        // last power no longer counts (spec 3.2 *Power source and the power
        // keys*).
        if lost_power
            && !self
                .devices
                .iter()
                .any(|d| d.delivers_power() && d.power_w.is_some())
            && let Some(s) = client.power_source_lost()
        {
            samples.push(s);
        }
        samples
    }

    /// One frame of trainer control (`dt_s` of game time, at `now_s`):
    /// the workout (it sets the mode) then SIM / ERG from the road. The
    /// command for every device and the virtual trainer, if one is due.
    pub fn control(&mut self, dt_s: f64, now_s: f64, client: &ClientCore) -> Option<DeviceCommand> {
        // (It begins with the ride's first picture, spec 3.2.8 stage 10.)
        if client.rider_id().is_some() && !client.waits_at_start() {
            let lines =
                self.workout
                    .update(dt_s, client.own_power_w(), self.ftp_w, &mut self.trainer);
            self.messages.extend(lines);
        }
        let cmd = self.trainer.follow(now_s, client)?;
        for d in &self.devices {
            if let Some(a) = &d.access
                && !a.status().is_some_and(|s| s.allowed)
            {
                continue;
            }
            let _ = d.commands.send(cmd);
        }
        self.last_command = Some(cmd);
        self.commands_sent += 1;
        Some(cmd)
    }

    /// The console lines since the last call.
    pub fn take_messages(&mut self) -> Vec<String> {
        std::mem::take(&mut self.messages)
    }

    /// The devices part of the HUD's status line.
    pub fn status(&self, virtual_w: f64) -> String {
        let mut parts: Vec<String> = self
            .devices
            .iter()
            .map(|d| match (d.state, d.power_w, d.heart_rate_bpm) {
                (LinkState::Connecting, ..) => format!("{}: connecting …", d.name),
                (LinkState::Reconnecting, ..) => format!("{}: reconnecting …", d.name),
                (LinkState::Failed(_), ..) => format!("{}: not connected", d.name),
                (LinkState::Connected(_), Some(w), _) => format!("{} {w:.0} W", d.name),
                (LinkState::Connected(_), None, Some(hr)) => {
                    format!("{} {hr:.0} bpm", d.name)
                }
                (LinkState::Connected(_), None, None) => d.name.clone(),
            })
            .collect();
        if self.uses_virtual() {
            let why = match self.bluetooth {
                Bluetooth::Missing => " (no Web Bluetooth here)",
                Bluetooth::NoAdapter => " (Bluetooth may be off)",
                _ => "",
            };
            parts.insert(0, format!("Virtual trainer {virtual_w:.0} W{why}"));
        }
        parts.push(self.trainer.status());
        parts.join(" | ")
    }

    /// `devices.list`.
    pub fn list(&self) -> String {
        let mut out = format!(
            "Web Bluetooth: {}",
            match self.bluetooth {
                Bluetooth::Unknown => "checking",
                Bluetooth::Missing => "not in this browser (virtual power)",
                Bluetooth::NoAdapter => "Bluetooth may be off, try the chooser",
                Bluetooth::Available => "available",
            }
        );
        out.push_str("\nrunning:");
        if self.devices.is_empty() {
            out.push_str(" none (virtual trainer)");
        }
        for d in &self.devices {
            let state = match d.state {
                LinkState::Connecting => "connecting".to_string(),
                LinkState::Connected(k) => format!("connected, {k}"),
                LinkState::Reconnecting => "reconnecting".to_string(),
                LinkState::Failed(why) => format!("failed: {why}"),
            };
            out.push_str(&format!(
                "\n  {} ({}, {state}, {} samples)",
                d.name,
                d.kind.label(),
                d.samples
            ));
        }
        out.push_str("\nremembered on this site:");
        if self.remembered.devices.is_empty() {
            out.push_str(" none");
        }
        for d in &self.remembered.devices {
            out.push_str(&format!("\n  {} ({}, id {})", d.name, d.kind.label(), d.id));
        }
        out.push_str(&format!("\ntrainer: {}", self.trainer.status()));
        out
    }

    /// The devices as JSON for the page's overlay and the browser test
    /// (`window.ocw.devices()`).
    pub fn json(&self, virtual_w: f64) -> serde_json::Value {
        let devices: Vec<serde_json::Value> = self
            .devices
            .iter()
            .map(|d| {
                let (state, kind) = match d.state {
                    LinkState::Connecting => ("connecting", None),
                    LinkState::Connected(k) => ("connected", Some(k)),
                    LinkState::Reconnecting => ("reconnecting", None),
                    LinkState::Failed(_) => ("failed", None),
                };
                let control = d.access.as_ref().and_then(|a| a.status()).map(|s| {
                    serde_json::json!({
                        "token": s.token, "ready": s.ready, "allowed": s.allowed, "refused": s.refused
                    })
                });
                serde_json::json!({
                    "name": d.name,
                    "id": d.id,
                    "as": d.kind.key(),
                    "state": state,
                    "kind": kind,
                    "power_w": d.power_w,
                    "cadence_rpm": d.cadence_rpm,
                    "guarded": d.access.is_some(),
                    "control": control,
                    "heart_rate_bpm": d.heart_rate_bpm,
                    "samples": d.samples,
                })
            })
            .collect();
        let remembered: Vec<serde_json::Value> = self
            .remembered
            .devices
            .iter()
            .map(|d| serde_json::json!({"name": d.name, "id": d.id, "as": d.kind.key()}))
            .collect();
        let command = self.last_command.map(|c| match c {
            DeviceCommand::SetSimulation(p) => serde_json::json!({
                "sim": {"grade": p.grade, "crr": p.crr, "cw": p.cw_kg_per_m,
                        "wind_mps": p.wind_speed_mps, "mass_kg": p.mass_kg}
            }),
            DeviceCommand::SetTargetPower(w) => serde_json::json!({"erg_w": w}),
            other => serde_json::json!(format!("{other:?}")),
        });
        serde_json::json!({
            "bluetooth": format!("{:?}", self.bluetooth),
            "virtual": self.uses_virtual(),
            "virtual_w": virtual_w,
            "devices": devices,
            "remembered": remembered,
            "trainer": self.trainer.status(),
            "mode": self.trainer.mode().to_string(),
            "last_command": command,
            "commands_sent": self.commands_sent,
            // Settings → Devices → Heart rate (spec 3.4.2; the browser test).
            "hr_paired": self.hr.id,
            "hr_reconnect": self.hr.reconnect,
        })
    }

    /// Settings → Devices (the shared page, spec §3.2.1
    /// *Devices*): the browser's chooser, the running devices, then the
    /// remembered ones not running.
    pub fn menu_info(&self) -> DevicesInfo {
        let remembered = |id: &str| self.remembered.kind_of(id).is_some();
        let mut entries: Vec<Entry> = self
            .devices
            .iter()
            .map(|d| Entry {
                id: d.id.clone(),
                name: d.name.clone(),
                role: Role::of_kind(d.kind),
                rssi: None,
                link: d.state.link(),
                remembered: remembered(&d.id),
                heart_rate: None,
                cadence: None,
                reading: None,
                calibration: None,
                trainer: None,
            })
            .collect();
        for r in &self.remembered.devices {
            if !entries.iter().any(|e| e.id == r.id) {
                entries.push(Entry {
                    id: r.id.clone(),
                    name: r.name.clone(),
                    role: Role::of_kind(r.kind),
                    rssi: None,
                    link: Link::Idle,
                    remembered: true,
                    heart_rate: None,
                    cadence: None,
                    reading: None,
                    calibration: None,
                    trainer: None,
                });
            }
        }
        // The ANT+ sensors the search found (connected by id).
        for f in &self.ant_found {
            if !entries.iter().any(|e| e.id == f.id) {
                entries.push(Entry {
                    id: f.id.clone(),
                    name: f.name.clone().unwrap_or_else(|| f.id.clone()),
                    role: Role::of(f.name.as_deref(), &f.profiles).unwrap_or(Role::HeartRate),
                    rssi: f.rssi,
                    link: Link::Idle,
                    remembered: false,
                    heart_rate: None,
                    cadence: None,
                    reading: None,
                    calibration: None,
                    trainer: None,
                });
            }
        }
        DevicesInfo {
            scan: Scan::Chooser(match self.bluetooth {
                Bluetooth::Missing => Some("no Web Bluetooth in this browser".into()),
                Bluetooth::Unknown | Bluetooth::Available | Bluetooth::NoAdapter => None,
            }),
            entries,
            messages: self.recent.messages.clone(),
            file: Some("this browser (localStorage)".into()),
            virtual_trainer: self.uses_virtual(),
            bridge: Some(self.bridge_info.clone()),
            ant: self.ant_info.clone(),
            hr: self.hr_info(),
            // The power now comes from the ride (plugin.rs); steering
            // devices are filled by their layer.
            ..Default::default()
        }
    }

    /// Settings → Devices → Heart rate's part of the page's model.
    fn hr_info(&self) -> HrInfo {
        let now = web_time::Instant::now();
        let secs = |t: web_time::Instant| now.saturating_duration_since(t).as_secs() as u32;
        let mut live: Vec<HrLive> = self
            .devices
            .iter()
            .map(|d| HrLive {
                id: d.id.clone(),
                bpm: d.heart_rate_bpm.map(|b| b.round() as u16),
                seen_s: d.hr_at.map(secs),
                battery: d.battery,
                waiting_s: d.hr_at.is_none().then(|| secs(d.started)),
            })
            .collect();
        for f in &self.ant_found {
            if let Some(b) = f.heart_rate
                && !live.iter().any(|l| l.id == f.id)
            {
                live.push(HrLive {
                    id: f.id.clone(),
                    bpm: Some(u16::from(b)),
                    ..Default::default()
                });
            }
        }
        HrInfo {
            paired: self.hr.id.clone(),
            reconnect: self.hr.reconnect,
            live,
            source: self
                .hr_source()
                .and_then(|id| self.devices.iter().find(|d| d.id == id))
                .map(|d| d.name.clone()),
            bluetooth: match self.bluetooth {
                Bluetooth::Missing => Some(ocw_client::menu::heart_rate::NO_WEB_BLUETOOTH.into()),
                Bluetooth::Unknown | Bluetooth::Available | Bluetooth::NoAdapter => None,
            },
            scanned: self.ant_scanned,
        }
    }

    /// `trainer.mode sim|erg|off` (ERG keeps its target, else 150 W).
    pub fn set_mode(&mut self, mode: &str) -> Result<String, String> {
        let mode = match mode {
            "sim" => TrainerMode::Sim,
            "off" => TrainerMode::Off,
            "erg" => match self.trainer.mode() {
                erg @ TrainerMode::Erg { .. } => erg,
                _ => TrainerMode::Erg { target_w: 150.0 },
            },
            other => return Err(format!("unknown mode {other} (sim, erg, off)")),
        };
        self.trainer.set_mode(mode);
        Ok(format!("trainer mode {mode}"))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::time::Duration;

    use ocw_server::local::FrameServer;
    use ocw_world::Route;

    use super::*;

    /// A backend's two ends: the app's handle, and the device side.
    fn backend(name: &str) -> (DeviceHandle, Sender<DeviceEvent>, Receiver<DeviceCommand>) {
        let (ev_tx, ev_rx) = mpsc::channel();
        let (cmd_tx, cmd_rx) = mpsc::channel();
        (
            DeviceHandle {
                name: name.into(),
                events: ev_rx,
                commands: cmd_tx,
            },
            ev_tx,
            cmd_rx,
        )
    }

    fn power(w: f64) -> DeviceEvent {
        DeviceEvent::Power {
            watts: w,
            cadence_rpm: Some(88.0),
            timestamp: Duration::from_millis(250),
        }
    }

    fn joined_client() -> ClientCore {
        let route = Route::test_hills();
        let mut client = ClientCore::new(route.clone(), "Web", RiderProfile::default());
        let course: ocw_server::Course = route.into();
        let mut server = FrameServer::new(course, 0, 0.0);
        server.send(&client.hello());
        server.advance(0.1);
        for m in server.drain() {
            client.on_server_message(&m, 0.1);
        }
        assert!(client.rider_id().is_some());
        client
    }

    #[test]
    fn devices_replace_the_virtual_trainer_and_report_their_state() {
        let mut d = WebDevices::new(RiderProfile::default(), 200.0);
        let mut client = joined_client();
        assert!(d.uses_virtual());
        assert!(
            d.status(200.0)
                .starts_with("Virtual trainer 200 W | trainer SIM")
        );
        // A heart-rate strap alone keeps the virtual power.
        let (hr, hr_tx, _hr_cmds) = backend("TICKR");
        d.add(hr, DeviceKind::HeartRate, "hr-1".into());
        assert!(d.uses_virtual());
        let (kickr, tx, cmds) = backend("KICKR");
        assert_eq!(
            d.add(kickr, DeviceKind::Trainer, "k-1".into()),
            "KICKR: connecting (trainer)"
        );
        assert!(!d.uses_virtual());
        assert!(
            d.status(200.0)
                .starts_with("TICKR: connecting … | KICKR: connecting …")
        );
        tx.send(DeviceEvent::Connected {
            kind: "smart trainer (FTMS)",
        })
        .unwrap();
        tx.send(power(234.0)).unwrap();
        hr_tx
            .send(DeviceEvent::Connected {
                kind: "heart-rate sensor",
            })
            .unwrap();
        hr_tx
            .send(DeviceEvent::HeartRate {
                bpm: 131.0,
                timestamp: Duration::ZERO,
            })
            .unwrap();
        let samples = d.poll(&mut client);
        assert_eq!(samples.len(), 1);
        assert_eq!(client.power_w(), 234.0);
        assert!(!client.virtual_power());
        assert_eq!(
            d.take_messages(),
            [
                "TICKR: connected (heart-rate sensor), remembered in this browser",
                "KICKR: connected (smart trainer (FTMS)), remembered in this browser"
            ]
        );
        assert!(d.remembered_changed);
        let status = d.status(200.0);
        assert!(
            status.starts_with("TICKR 131 bpm | KICKR 234 W | trainer"),
            "{status}"
        );
        // SIM commands reach every device.
        let cmd = d.control(0.02, 0.2, &client).expect("first SIM");
        assert!(matches!(cmd, DeviceCommand::SetSimulation(_)));
        assert_eq!(cmds.try_iter().collect::<Vec<_>>(), [cmd]);
        // A drop: reconnecting, said once.
        tx.send(DeviceEvent::Disconnected).unwrap();
        tx.send(DeviceEvent::Disconnected).unwrap();
        d.poll(&mut client);
        assert_eq!(d.take_messages(), ["KICKR: disconnected, reconnecting"]);
        assert!(d.status(200.0).contains("KICKR: reconnecting …"));
        assert!(!d.uses_virtual(), "no virtual power while it reconnects");
        // Both remembered, newest first; forgetting the trainer stops it.
        assert_eq!(d.remembered.devices[0].name, "KICKR");
        assert!(
            d.list()
                .contains("KICKR (trainer, reconnecting, 1 samples)")
        );
        assert_eq!(d.forget("kickr"), 1);
        assert_eq!(cmds.try_recv(), Ok(DeviceCommand::Shutdown));
        assert!(d.uses_virtual());
        // The shared Devices page: the strap running, the KICKR gone
        // (forgotten), the chooser rows first.
        let info = d.menu_info();
        assert_eq!(info.entries.len(), 1);
        assert_eq!(info.entries[0].name, "TICKR");
        assert!(info.entries[0].remembered);
        assert_eq!(info.scan, Scan::Chooser(None));
        assert!(info.virtual_trainer);
        let rows =
            ocw_client::menu::devices::rows(ocw_client::menu::pages::Page::DeviceSearch, &info);
        assert_eq!(rows[0].label, "Add a trainer");
        // Then the devices; the sensor bridge (spec 14 Phase 10, 10D.2) is
        // on Devices -> Trainer (one Devices menu, 2026-12-11).
        assert_eq!(rows[3].label, "TICKR");
        let trainer =
            ocw_client::menu::devices::rows(ocw_client::menu::pages::Page::Trainer, &info);
        assert!(
            trainer
                .iter()
                .any(|r| r.label == "Use a trainer from another device")
        );
        let json = d.json(200.0);
        assert_eq!(json["virtual"], true);
        assert_eq!(json["devices"][0]["name"], "TICKR");
        assert!(json["last_command"]["sim"]["grade"].is_number());
    }

    /// The sensor bridge (spec 14 Phase 10, 10D.2) is a trainer of the ride
    /// – its readings become samples, its control goes to it – but it is
    /// never remembered as a Bluetooth device (its code is kept apart).
    #[test]
    fn the_bridge_drives_the_ride_but_is_not_remembered() {
        let mut d = WebDevices::new(RiderProfile::default(), 200.0);
        let mut client = joined_client();
        let (h, tx, cmds) = backend(crate::bridge::BRIDGE_NAME);
        d.add(h, DeviceKind::Trainer, crate::bridge::BRIDGE_ID.into());
        tx.send(DeviceEvent::Connected {
            kind: ocw_bridge::relay::KIND,
        })
        .unwrap();
        tx.send(DeviceEvent::Power {
            watts: 231.0,
            cadence_rpm: Some(88.0),
            timestamp: Duration::from_millis(250),
        })
        .unwrap();
        let samples = d.poll(&mut client);
        assert_eq!(samples.len(), 1);
        assert!(!d.uses_virtual());
        assert_eq!(client.power_w(), 231.0);
        assert!(d.remembered.devices.is_empty());
        assert!(!d.remembered_changed);
        // `bridge.stop`: forgotten, the backend hears Shutdown.
        assert_eq!(d.forget(crate::bridge::BRIDGE_ID), 1);
        assert_eq!(cmds.try_recv(), Ok(DeviceCommand::Shutdown));
        assert!(d.uses_virtual());
    }

    #[test]
    fn stopping_the_bridge_resumes_virtual_power_in_the_ride() {
        use crate::session::{SessionConfig, WebSession};

        let mut ride = WebSession::new(
            SessionConfig {
                power_w: 165.0,
                bots: 0,
                ..Default::default()
            },
            None,
        );
        ride.frame(0.25, 0.25);
        assert_eq!(ride.client.power_w(), 165.0);
        let (bridge, tx, _cmds) = backend(crate::bridge::BRIDGE_NAME);
        ride.devices
            .add(bridge, DeviceKind::Trainer, crate::bridge::BRIDGE_ID.into());
        tx.send(power(227.0)).unwrap();
        ride.frame(0.25, 0.5);
        assert_eq!(ride.client.power_w(), 227.0);
        assert!(!ride.client.virtual_power());

        assert_eq!(ride.devices.forget(crate::bridge::BRIDGE_ID), 1);
        ride.frame(0.25, 0.75);
        assert_eq!(ride.client.power_w(), 165.0);
        assert!(ride.client.virtual_power());
    }

    #[test]
    fn forgetting_a_power_device_only_resets_the_last_source() {
        let mut d = WebDevices::new(RiderProfile::default(), 200.0);
        let mut client = joined_client();
        let (trainer, tx, _cmds) = backend("Trainer");
        let (meter, mx, _meter_cmds) = backend("Pedals");
        d.add(trainer, DeviceKind::Trainer, "t".into());
        d.add(meter, DeviceKind::PowerMeter, "m".into());
        tx.send(power(150.0)).unwrap();
        mx.send(power(210.0)).unwrap();
        d.poll(&mut client);
        assert_eq!(client.power_w(), 210.0);
        assert_eq!(d.forget("PEDALS"), 1);
        assert!(d.poll(&mut client).is_empty());
        tx.send(power(175.0)).unwrap();
        assert_eq!(d.poll(&mut client).len(), 1);
        assert_eq!(client.power_w(), 175.0);

        assert_eq!(d.forget("all"), 1);
        assert_eq!(d.poll(&mut client).len(), 1);
        assert_eq!(client.power_w(), 0.0);
        assert!(d.poll(&mut client).is_empty());
    }

    #[test]
    fn replacing_a_power_device_waits_for_the_first_poll_before_resetting() {
        let mut d = WebDevices::new(RiderProfile::default(), 200.0);
        let mut client = joined_client();
        let (first, tx, _cmds) = backend("Trainer");
        d.add(first, DeviceKind::Trainer, "t".into());
        tx.send(power(130.0)).unwrap();
        d.poll(&mut client);
        let (second, tx, _cmds) = backend("Trainer");
        d.add(second, DeviceKind::Trainer, "t".into());
        tx.send(power(180.0)).unwrap();
        assert_eq!(d.poll(&mut client).len(), 1);
        assert_eq!(client.power_w(), 180.0);

        assert!(client.set_key_power(50.0).is_some());
        let (pending, _tx, _cmds) = backend("Trainer");
        d.add(pending, DeviceKind::Trainer, "t".into());
        assert_eq!(d.poll(&mut client).len(), 1);
        assert_eq!(client.device_power_w(), 0.0);
        assert_eq!(client.power_w(), 50.0);
    }

    /// Remembered only once connected (as on the desktop); a failure says
    /// why; remembered devices show on the Devices page when not running.
    #[test]
    fn devices_are_remembered_once_connected() {
        let mut d = WebDevices::new(RiderProfile::default(), 200.0);
        let mut client = joined_client();
        let (kickr, tx, _cmds) = backend("KICKR");
        d.add(kickr, DeviceKind::Trainer, "k-1".into());
        assert!(d.remembered.devices.is_empty());
        tx.send(DeviceEvent::Failed {
            reason: ocw_devices::FailReason::NotFound,
        })
        .unwrap();
        tx.send(DeviceEvent::Disconnected).unwrap();
        d.poll(&mut client);
        assert!(d.remembered.devices.is_empty() && !d.remembered_changed);
        assert_eq!(
            d.menu_info().entries[0].link,
            Link::Failed(ocw_devices::FailReason::NotFound.text().into())
        );
        assert!(d.take_messages()[0].starts_with("KICKR: not found"));
        tx.send(DeviceEvent::Connected {
            kind: "Wahoo KICKR",
        })
        .unwrap();
        d.poll(&mut client);
        assert_eq!(d.remembered.kind_of("k-1"), Some(DeviceKind::Trainer));
        // Forgotten while running: off the page; a remembered one not
        // running stays listed.
        d.remembered.remember(RememberedDevice {
            kind: DeviceKind::HeartRate,
            id: "hr-9".into(),
            name: "Old strap".into(),
        });
        let info = d.menu_info();
        assert_eq!(info.entries.len(), 2);
        assert_eq!(info.entries[1].link, Link::Idle);
        assert_eq!(d.forget("k-1"), 1);
        assert_eq!(d.menu_info().entries.len(), 1);
    }

    #[test]
    fn erg_and_workouts_drive_the_trainer() {
        let mut d = WebDevices::new(RiderProfile::default(), 250.0);
        let client = joined_client();
        let (kickr, _tx, cmds) = backend("KICKR");
        d.add(kickr, DeviceKind::Trainer, "k".into());
        assert_eq!(d.set_mode("erg").unwrap(), "trainer mode ERG 150 W");
        assert_eq!(
            d.control(0.02, 0.1, &client),
            Some(DeviceCommand::SetTargetPower(150.0))
        );
        assert!(d.set_mode("fast").is_err());
        d.set_mode("sim").unwrap();
        // A workout: ERG with its first target (of the FTP), SIM after stop.
        d.workout
            .load(ocw_client::workout::example("short-demo").unwrap())
            .unwrap();
        d.workout.start().unwrap();
        // It stands until the ride is in sight.
        let mut covered = joined_client();
        covered.wait_at_start();
        let stands = d.workout.panel(250.0);
        d.control(5.0, 0.2, &covered);
        assert_eq!(d.workout.panel(250.0), stands);
        d.control(0.02, 0.2, &client);
        assert!(
            matches!(d.trainer.mode(), TrainerMode::Erg { .. }),
            "{}",
            d.trainer.mode()
        );
        let sent: Vec<DeviceCommand> = cmds.try_iter().collect();
        assert!(
            sent.iter()
                .any(|c| matches!(c, DeviceCommand::SetTargetPower(_)))
        );
        d.workout.stop(&mut d.trainer).unwrap();
        assert_eq!(d.trainer.mode(), TrainerMode::Sim);
        // A device added later gets the latest target at once.
        let (late, _ltx, late_cmds) = backend("Late");
        d.add(late, DeviceKind::PowerMeter, "p".into());
        assert_eq!(late_cmds.try_recv().ok(), d.last_command);
        assert_eq!(d.json(0.0)["commands_sent"], d.commands_sent);
    }

    /// ANT+ over WebUSB (spec 14 Phase 17 A5): the search's finds are
    /// listed, a found power meter connects by id, replaces the virtual
    /// trainer and is remembered with its `ant:` id.
    #[test]
    fn ant_sensors_found_connect_and_ride_like_bluetooth_ones() {
        use ocw_devices::ant::{AntDeviceId, AntProfile};
        let mut d = WebDevices::new(RiderProfile::default(), 200.0);
        let mut client = joined_client();
        let (tx, rx) = mpsc::channel();
        d.start_ant_scan(rx, 0.0, 10.0);
        assert!(d.ant_scanning());
        assert_eq!(d.ant_scan_left(3.2), Some(7));
        let strap = AntDeviceId::new(AntProfile::HeartRate, 1234, 1);
        let meter = AntDeviceId::new(AntProfile::BikePower, 5678, 5);
        tx.send(strap.found(Some(-60))).unwrap();
        tx.send(meter.found(None)).unwrap();
        tx.send(strap.found(Some(-55))).unwrap();
        d.poll_ant_scan(1.0);
        assert_eq!(
            d.take_messages(),
            ["found ANT+ heart rate 1234", "found ANT+ power 5678"]
        );
        let info = d.menu_info();
        let roles: Vec<Role> = info.entries.iter().map(|e| e.role).collect();
        assert_eq!(roles, [Role::HeartRate, Role::Power]);
        assert_eq!(info.entries[0].rssi, Some(-55));
        // The search ends (the stick closed its sender).
        drop(tx);
        d.poll_ant_scan(2.0);
        assert!(!d.ant_scanning());
        assert_eq!(
            d.take_messages(),
            ["ANT+ search done: 2 found, choose one to connect it"]
        );
        // The power meter through the stick: the ride's power.
        let id = meter.to_string();
        let (h, ptx, _cmds) = backend(&d.ant_name(&id));
        assert_eq!(h.name, "ANT+ power 5678");
        d.add(h, crate::ant::kind_of(&id).unwrap(), id.clone());
        assert!(!d.uses_virtual());
        ptx.send(DeviceEvent::Connected {
            kind: "power meter (ANT+)",
        })
        .unwrap();
        ptx.send(power(247.0)).unwrap();
        assert_eq!(d.poll(&mut client).len(), 1);
        assert_eq!(client.power_w(), 247.0);
        assert_eq!(d.remembered.kind_of(&id), Some(DeviceKind::PowerMeter));
        // Running first, the strap found still listed once.
        let ids: Vec<String> = d.menu_info().entries.into_iter().map(|e| e.id).collect();
        assert_eq!(ids, [id, strap.to_string()]);
    }

    #[test]
    fn without_web_bluetooth_the_virtual_trainer_says_why() {
        let mut d = WebDevices::new(RiderProfile::default(), 200.0);
        d.bluetooth = Bluetooth::Missing;
        assert!(
            d.status(180.0)
                .starts_with("Virtual trainer 180 W (no Web Bluetooth here)")
        );
        assert!(d.list().starts_with("Web Bluetooth: not in this browser"));
        d.bluetooth = Bluetooth::NoAdapter;
        assert!(d.status(180.0).contains("(Bluetooth may be off)"));
        assert!(NO_WEB_BLUETOOTH.contains("Safari") && NO_WEB_BLUETOOTH.contains("Chrome"));
    }

    /// Settings → Devices → Heart rate in the browser (spec 3.4.2): the strap
    /// the chooser gives for `hr.pair bluetooth` becomes the paired one
    /// (kept: `hr_changed`); its heart rate wins over the trainer's; a
    /// second strap paired replaces it (forgotten); *Reconnect at start*
    /// off keeps it from reconnecting; Forget: the trainer's counts again.
    #[test]
    fn the_paired_strap_wins_and_is_kept_replaced_and_forgotten() {
        let mut d = WebDevices::new(RiderProfile::default(), 200.0);
        let mut client = joined_client();
        let hr = |bpm| DeviceEvent::HeartRate {
            bpm,
            timestamp: Duration::from_millis(250),
        };
        let (kickr, k_tx, _k_cmds) = backend("KICKR");
        d.add(kickr, DeviceKind::Trainer, "k-1".into());
        k_tx.send(hr(99.0)).unwrap();
        d.poll(&mut client);
        assert_eq!(client.heart_rate_bpm(), Some(99.0));
        assert_eq!(d.menu_info().hr.source.as_deref(), Some("KICKR"));
        // `hr.pair bluetooth`: the chooser's strap is paired.
        d.pair_next_strap = true;
        let (strap, s_tx, _s_cmds) = backend("Made-up HR");
        let line = d.add(strap, DeviceKind::HeartRate, "hr-1".into());
        assert!(
            line.contains("Made-up HR is the heart-rate sensor"),
            "{line}"
        );
        assert!(!d.pair_next_strap);
        assert!(std::mem::take(&mut d.hr_changed));
        assert_eq!(d.hr.id.as_deref(), Some("hr-1"));
        s_tx.send(DeviceEvent::Connected {
            kind: "heart-rate sensor",
        })
        .unwrap();
        s_tx.send(hr(130.0)).unwrap();
        k_tx.send(hr(99.0)).unwrap();
        d.poll(&mut client);
        assert_eq!(
            client.heart_rate_bpm(),
            Some(130.0),
            "the paired strap wins"
        );
        let info = d.menu_info();
        let page =
            ocw_client::menu::heart_rate::rows(ocw_client::menu::pages::Page::HeartRate, &info);
        assert_eq!(page[0].label, "Made-up HR");
        assert_eq!(page[0].value.as_deref(), Some("Bluetooth"));
        assert!(page[2].value.as_deref().unwrap().starts_with("130 bpm"));
        // A second strap paired: the first is stopped and forgotten.
        let (other, _o_tx, _o_cmds) = backend("Made-up HR 2");
        d.add(other, DeviceKind::HeartRate, "hr-2".into());
        assert!(d.pair_hr("hr-2").is_ok());
        assert!(!d.devices.iter().any(|x| x.id == "hr-1"));
        assert!(d.remembered.kind_of("hr-1").is_none());
        assert!(
            d.pair_hr("k-1").is_err(),
            "a trainer is no heart-rate sensor"
        );
        // Reconnect at start off: the paired strap waits, others do not.
        assert!(d.reconnects_at_start("hr-2"));
        d.set_hr_reconnect(false);
        assert!(!d.reconnects_at_start("hr-2") && d.reconnects_at_start("k-1"));
        let kept = HrPairing::parse(&d.hr.to_text());
        assert_eq!(kept, d.hr);
        // Forget: the trainer's heart rate counts again.
        assert_eq!(
            d.forget_hr().unwrap(),
            "forgot the heart-rate sensor Made-up HR 2"
        );
        assert!(d.forget_hr().is_err());
        k_tx.send(hr(101.0)).unwrap();
        d.poll(&mut client);
        assert_eq!(client.heart_rate_bpm(), Some(101.0));
    }

    #[test]
    fn guarded_devices_start_without_a_cached_command_and_stop_on_removal() {
        let mut d = WebDevices::new(RiderProfile::default(), 200.);
        d.last_command = Some(DeviceCommand::SetTargetPower(275.));
        let (handle, events, commands) = backend("Meter");
        let gate = Arc::new(TrainerAccess::new(true));
        d.add_with_access(handle, DeviceKind::Trainer, "bt".into(), Some(gate));
        assert!(commands.try_recv().is_err());
        events
            .send(DeviceEvent::Connected { kind: "trainer" })
            .unwrap();
        events.send(power(123.)).unwrap();
        let mut client = joined_client();
        d.poll(&mut client);
        assert_eq!(d.json(0.)["devices"][0]["cadence_rpm"], 88.);
        d.control(0.1, 0., &client);
        assert!(commands.try_recv().is_err());
        d.devices[0].power_at = Some(web_time::Instant::now() - STALE_AFTER);
        d.poll(&mut client);
        assert_eq!(client.power_w(), 0.);
        assert!(d.json(0.)["devices"][0]["cadence_rpm"].is_null());
        events.send(power(123.)).unwrap();
        d.poll(&mut client);
        assert_eq!(client.power_w(), 123.);
        events.send(power(300.)).unwrap();
        d.clear_browser_readings();
        d.poll(&mut client);
        assert_eq!(client.power_w(), 0.);
        assert!(d.json(0.)["devices"][0]["power_w"].is_null());
        d.retain_browser_devices(&["bt".into()]);
        assert!(!d.uses_virtual());
        d.retain_browser_devices(&[]);
        assert!(d.uses_virtual());
        assert_eq!(d.remembered.kind_of("bt"), Some(DeviceKind::Trainer));
        assert!(matches!(commands.try_recv(), Ok(DeviceCommand::Shutdown)));
    }

    /// Choosing a trainer again in Chromium restarts it when it hangs, or
    /// connects it as what it was chosen as now (a power meter, a strap);
    /// a guarded one keeps its one listener.
    #[test]
    fn choosing_a_device_again_restarts_it_unless_it_is_live() {
        use DeviceKind::{PowerMeter, Trainer};
        let mut d = WebDevices::new(RiderProfile::default(), 200.);
        assert!(!d.keeps_connection("t", Trainer, true));
        let (handle, events, _commands) = backend("KICKR");
        d.add(handle, Trainer, "t".into());
        // Still connecting: a new choice starts over, the list does not.
        assert!(!d.keeps_connection("t", Trainer, true));
        assert!(d.keeps_connection("t", Trainer, false));
        let mut client = joined_client();
        events
            .send(DeviceEvent::Connected { kind: "trainer" })
            .unwrap();
        d.poll(&mut client);
        assert!(d.keeps_connection("t", Trainer, true));
        assert!(!d.keeps_connection("t", PowerMeter, true));
        events.send(DeviceEvent::Disconnected).unwrap();
        d.poll(&mut client);
        assert!(!d.keeps_connection("t", Trainer, true));

        let (handle, _events, _commands) = backend("Guarded");
        let gate = Arc::new(TrainerAccess::new(true));
        d.add_with_access(handle, Trainer, "g".into(), Some(gate));
        assert!(d.keeps_connection("g", PowerMeter, true));
    }

    #[test]
    fn a_negative_availability_hint_never_disables_a_working_chooser() {
        let mut d = WebDevices::new(RiderProfile::default(), 200.);
        d.bluetooth = Bluetooth::NoAdapter;
        let info = d.menu_info();
        assert!(matches!(info.scan, Scan::Chooser(None)));
        assert!(info.hr.bluetooth.is_none());
    }

    /// A browser without a chooser explains what to check.
    #[test]
    fn without_web_bluetooth_the_heart_rate_page_says_why() {
        let mut d = WebDevices::new(RiderProfile::default(), 200.0);
        d.bluetooth = Bluetooth::Missing;
        let info = d.menu_info();
        assert_eq!(
            info.hr.bluetooth.as_deref(),
            Some(ocw_client::menu::heart_rate::NO_WEB_BLUETOOTH)
        );
        let rows =
            ocw_client::menu::heart_rate::rows(ocw_client::menu::pages::Page::HeartRateScan, &info);
        assert_eq!(rows[0].label, "Bluetooth");
        assert_eq!(
            rows[0].confirm,
            Some(ocw_client::menu::pages::Activate::Disabled)
        );
    }
}
