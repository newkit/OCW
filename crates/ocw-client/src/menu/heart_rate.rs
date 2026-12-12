//! Settings → Devices → Heart rate (spec 3.4.2 *Heart-rate sensor*; the
//! Devices menu of 2026-12-11), Bevy-free
//! and shared by both apps: the paired sensor (name, ANT+ or Bluetooth, its
//! ANT+ device number or Bluetooth signal, battery, live heart rate and when
//! it last sent, connected / searching / lost), **Discover** (ANT+ and
//! Bluetooth at once, the sensors listed as they are found, with a preview
//! of their heart rate where the radio gives one), **Pair** (connect, show
//! the heart rate, keep it for the next start), *Reconnect at start*,
//! *Forget sensor* and *Pair a different sensor*.
//!
//! It is a view of the Devices pages' model ([`DevicesInfo`]: the same
//! entries, scan and ANT+ state) plus [`HrInfo`], so there is one device
//! layer: the apps' `hr.*` console lines (`hr.scan`, `hr.pair <id>`,
//! `hr.forget`, `hr.reconnect on|off`) run the same code as Devices.
//!
//! **Which heart rate counts** (the Q6 (c) rule of spec 14 Phase 17,
//! extended): the paired sensor's while it runs – also while it is lost
//! (no switching to a trainer's or a watch's heart rate then: the HUD shows
//! none); with no sensor paired, the first device that sends one.

use ocw_devices::ant::AntDeviceId;

use super::devices::{AntInfo, DevicesInfo, Entry, Link, Role, SCAN_SECONDS, Scan};
use super::pages::{Activate, Page, Row, info_row, open_row, short_label};

/// The page's note.
pub const NOTE: &str = "One heart-rate sensor, ANT+ or Bluetooth. Once paired it reconnects at every start, and its heart rate is used before a trainer's or a watch's.";
/// Discover's note.
pub const SCAN_NOTE: &str = "ANT+ and Bluetooth are searched at the same time. Wear the strap (wet the electrodes) so it wakes up.";
/// A found sensor's note.
pub const SENSOR_NOTE: &str =
    "Pair it: it connects, shows its heart rate to check, and is kept for the next start.";
/// Without the ANT+ network key or a stick: where the how-to is.
pub const ANT_HOW_TO: &str = "README";
/// The browser without Web Bluetooth (Safari and every browser on iOS use
/// WebKit, which has none; Firefox has none either).
pub const NO_WEB_BLUETOOTH: &str = "none in Safari, iOS, Firefox";

/// A sensor that sent nothing for this long is *lost* (s).
pub const LOST_AFTER_S: u32 = 5;
/// A connection that gave no heart rate for this long says so (s): the
/// strap is not worn, dry, or out of range.
pub const PAIR_TIMEOUT_S: u32 = 15;

/// What the apps add to [`DevicesInfo`] for this page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HrInfo {
    /// The paired sensor's id (desktop: `ocw.toml [devices] heart_rate`;
    /// the browser: this site's storage).
    pub paired: Option<String>,
    /// The paired sensor connects at the start (`[devices] hr_reconnect`,
    /// default on).
    pub reconnect: bool,
    /// Live readings of the running devices and the scan's previews.
    pub live: Vec<HrLive>,
    /// The device whose heart rate is used now (its name).
    pub source: Option<String>,
    /// Why there is no Bluetooth here (`None`: there is).
    pub bluetooth: Option<String>,
    /// A discovery ran and ended (the row says *Scan again*).
    pub scanned: bool,
}

impl Default for HrInfo {
    fn default() -> Self {
        Self {
            paired: None,
            reconnect: true,
            live: Vec::new(),
            source: None,
            bluetooth: None,
            scanned: false,
        }
    }
}

/// One device's heart rate as the page shows it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HrLive {
    pub id: String,
    /// The latest heart rate (bpm); for a sensor that is only found, the
    /// scan's preview.
    pub bpm: Option<u16>,
    /// Seconds since it last sent one (`None`: not yet, or only found).
    pub seen_s: Option<u32>,
    /// Its battery (%), if it tells.
    pub battery: Option<u8>,
    /// Seconds since its connection started without any heart rate yet.
    pub waiting_s: Option<u32>,
}

/// A sensor's state on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HrState {
    /// Connected and sending.
    Connected,
    /// Connecting, or connected without a heart rate yet.
    Searching,
    /// Connected or connecting for [`PAIR_TIMEOUT_S`] without any heart
    /// rate: not worn, dry, or out of range.
    NoSignal,
    /// It sent before and stopped ([`LOST_AFTER_S`]), or the link dropped
    /// (the backend reconnects).
    Lost,
    /// Not connected (*Reconnect at start* is off, or it is only found).
    Off,
}

impl HrState {
    pub fn text(self) -> &'static str {
        match self {
            Self::Connected => "connected",
            Self::Searching => "searching ...",
            Self::NoSignal => "no signal: wear it, wet the strap",
            Self::Lost => "lost, searching ...",
            Self::Off => "not connected",
        }
    }
}

impl HrInfo {
    pub fn live(&self, id: &str) -> Option<&HrLive> {
        self.live.iter().find(|l| l.id == id)
    }
}

/// A device's state from its link and its readings.
pub fn state(e: &Entry, live: Option<&HrLive>) -> HrState {
    let seen = live.and_then(|l| l.seen_s);
    let waiting = live.and_then(|l| l.waiting_s).unwrap_or(0);
    match &e.link {
        Link::Idle => HrState::Off,
        Link::Reconnecting => HrState::Lost,
        Link::Failed(_) if seen.is_some() => HrState::Lost,
        Link::Connected(_) => match seen {
            Some(s) if s <= LOST_AFTER_S => HrState::Connected,
            Some(_) => HrState::Lost,
            None if waiting >= PAIR_TIMEOUT_S => HrState::NoSignal,
            None => HrState::Searching,
        },
        Link::Connecting | Link::Failed(_) if waiting >= PAIR_TIMEOUT_S => HrState::NoSignal,
        Link::Connecting | Link::Failed(_) => HrState::Searching,
    }
}

/// The heart-rate sensors of the list (indices into `info.entries`): ANT+
/// and Bluetooth merged, in the list's order.
pub fn sensors(info: &DevicesInfo) -> Vec<usize> {
    info.entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.role == Role::HeartRate)
        .map(|(i, _)| i)
        .collect()
}

/// The paired sensor's entry.
pub fn paired(info: &DevicesInfo) -> Option<(usize, &Entry)> {
    let id = info.hr.paired.as_deref()?;
    info.entries.iter().enumerate().find(|(_, e)| e.id == id)
}

/// The paired sensor's name, or "not paired".
pub fn summary(info: &DevicesInfo) -> String {
    match paired(info) {
        Some((_, e)) => short_label(&e.name, 20),
        None => "not paired".into(),
    }
}

/// The Devices page's *Heart rate* value: "TICKR 1234, connected, 142
/// bpm", "TICKR 1234, searching", "from Wahoo KICKR" (no sensor paired,
/// another device gives it), "not set".
pub fn role_summary(info: &DevicesInfo) -> String {
    let Some(id) = info.hr.paired.as_deref() else {
        return match &info.hr.source {
            Some(name) => short_label(&format!("from {name}"), 28),
            None => "not set".into(),
        };
    };
    let entry = paired(info).map(|(_, e)| e);
    let live = info.hr.live(id);
    let name = entry.map_or(id, |e| e.name.as_str());
    let st = entry.map_or(HrState::Off, |e| state(e, live));
    let mut parts = vec![
        short_label(name, 16),
        match st {
            HrState::Connected => "connected",
            HrState::Searching | HrState::NoSignal | HrState::Lost => "searching",
            HrState::Off => "not connected",
        }
        .to_owned(),
    ];
    if st == HrState::Connected
        && let Some(b) = live.and_then(|l| l.bpm)
    {
        parts.push(format!("{b} bpm"));
    }
    if super::devices::battery_low(live.and_then(|l| l.battery)) {
        parts.push("battery low".into());
    }
    parts.join(", ")
}

/// "ANT+ 23456" / "Bluetooth -61 dBm" / "Bluetooth".
pub fn transport(e: &Entry) -> String {
    match AntDeviceId::parse(&e.id) {
        // ANT+ has no signal strength to show: the device number instead.
        Some(d) => format!("ANT+ {}", d.device_number),
        None => match e.rssi {
            Some(r) => format!("Bluetooth {r} dBm"),
            None => "Bluetooth".into(),
        },
    }
}

/// "142 bpm, 1 s ago", "72 bpm (scan)", "-".
fn bpm_text(live: Option<&HrLive>) -> String {
    match live {
        Some(HrLive {
            bpm: Some(b),
            seen_s: Some(s),
            ..
        }) => format!("{b} bpm, {s} s ago"),
        Some(HrLive {
            bpm: Some(b),
            seen_s: None,
            ..
        }) => format!("{b} bpm (scan)"),
        _ => "-".into(),
    }
}

/// Seconds the discovery still runs: the desktop's scan, or the browser's
/// ANT+ search.
pub fn scanning(info: &DevicesInfo) -> Option<u32> {
    match &info.scan {
        Scan::Scanning { left_s } => Some(*left_s),
        _ => info
            .ant
            .as_ref()
            .and_then(|a| a.web.as_ref())
            .and_then(|w| w.scanning),
    }
}

/// Whether the Bluetooth part is the browser's chooser.
fn chooser(info: &DevicesInfo) -> bool {
    matches!(info.scan, Scan::Chooser(_))
}

/// What keeps ANT+ from searching here (`None`: ready), and the row that
/// fixes it.
pub fn ant_problem(info: &DevicesInfo) -> Option<Row> {
    let Some(a) = &info.ant else {
        return Some(info_row("ANT+", Some("off in this app (--no-ant)".into())));
    };
    ant_problem_of(a)
}

fn ant_problem_of(a: &AntInfo) -> Option<Row> {
    if let Some(w) = &a.web {
        if !w.supported {
            // WebUSB: Chrome and Edge only (not Safari, iOS, Firefox).
            return Some(open_row(
                "ANT+",
                Some("no WebUSB here: Chrome, Edge".into()),
                Page::Ant,
            ));
        }
        if !w.granted {
            let mut r = Row::action("ANT+: add the USB stick", super::devices::ANT_ADD_COMMAND);
            r.value = Some("browser's list".into());
            return Some(r);
        }
    }
    if !a.key_set {
        return Some(open_row(
            "ANT+",
            Some(format!("network key needed ({ANT_HOW_TO})")),
            Page::Ant,
        ));
    }
    if !a.stick {
        return Some(open_row(
            "ANT+",
            Some(format!("no USB stick ({ANT_HOW_TO})")),
            Page::Ant,
        ));
    }
    None
}

/// The Bluetooth row when there is none (`None`: there is).
fn bluetooth_problem(info: &DevicesInfo) -> Option<Row> {
    let why = info.hr.bluetooth.as_ref()?;
    Some(Row {
        label: "Bluetooth".into(),
        value: Some(short_label(why, 40)),
        left: None,
        right: None,
        confirm: Some(Activate::Disabled),
    })
}

/// The rows of the heart-rate pages.
pub fn rows(page: Page, info: &DevicesInfo) -> Vec<Row> {
    match page {
        Page::HeartRate => home_rows(info),
        Page::HeartRateScan => scan_rows(info),
        Page::HeartRateSensor(i) => match info.entries.get(i) {
            Some(e) if e.role == Role::HeartRate => sensor_rows(e, info),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// The Discover row: start the scan and open the list (or just open it
/// while one runs).
fn discover_row(label: &str, info: &DevicesInfo) -> Row {
    let value = match (ant_problem(info).is_none(), info.hr.bluetooth.is_none()) {
        (true, true) => "ANT+ and Bluetooth",
        (true, false) => "ANT+",
        (false, true) => "Bluetooth",
        (false, false) => "nothing to search with",
    };
    Row {
        label: label.into(),
        value: Some(value.into()),
        left: None,
        right: None,
        confirm: Some(if scanning(info).is_some() {
            Activate::Open(Page::HeartRateScan)
        } else {
            Activate::RunOpen("hr.scan".into(), Page::HeartRateScan)
        }),
    }
}

fn home_rows(info: &DevicesInfo) -> Vec<Row> {
    let Some(id) = info.hr.paired.as_deref() else {
        // Not paired: discover, and what each radio can do here.
        let mut out = vec![discover_row("Discover sensors", info)];
        out.push(ant_problem(info).unwrap_or_else(|| info_row("ANT+", Some("ready".into()))));
        out.push(bluetooth_problem(info).unwrap_or_else(|| {
            info_row(
                "Bluetooth",
                Some(
                    if chooser(info) {
                        "the browser's list"
                    } else {
                        "ready"
                    }
                    .into(),
                ),
            )
        }));
        out.push(info_row("Heart rate now", Some(source_text(info))));
        return out;
    };
    let entry = paired(info).map(|(_, e)| e);
    let live = info.hr.live(id);
    let name = entry.map_or_else(|| id.to_owned(), |e| e.name.clone());
    let mut out = vec![info_row(
        &short_label(&name, 24),
        Some(entry.map_or_else(|| "-".into(), transport)),
    )];
    let st = entry.map_or(HrState::Off, |e| state(e, live));
    let mut state_text = st.text().to_owned();
    // The battery when it tells (a warning below 20 %).
    if let Some(b) = live.and_then(|l| l.battery) {
        state_text.push_str(&format!(", battery {}", super::devices::battery_text(b)));
    }
    let mut state_row = info_row("State", Some(short_label(&state_text, 40)));
    // Not connected (Reconnect at start off): Enter connects it now.
    if st == HrState::Off {
        state_row.confirm = Some(Activate::Command(format!("hr.pair {id}")));
        state_row.value = Some("not connected: Enter connects".into());
    }
    out.push(state_row);
    out.push(info_row("Heart rate", Some(bpm_text(live))));
    out.push(discover_row("Pair a different sensor", info));
    let mut r = Row::action(
        "Reconnect at start",
        format!(
            "hr.reconnect {}",
            if info.hr.reconnect { "off" } else { "on" }
        ),
    );
    r.value = Some(if info.hr.reconnect { "yes" } else { "no" }.into());
    out.push(r);
    out.push(Row::action("Forget sensor", "hr.forget"));
    out
}

/// "Wahoo KICKR, 121 bpm", "none".
fn source_text(info: &DevicesInfo) -> String {
    let Some(name) = &info.hr.source else {
        return "none".into();
    };
    let bpm = info
        .entries
        .iter()
        .find(|e| &e.name == name)
        .and_then(|e| info.hr.live(&e.id))
        .and_then(|l| l.bpm);
    match bpm {
        Some(b) => short_label(&format!("from {name}, {b} bpm"), 32),
        None => short_label(&format!("from {name}"), 32),
    }
}

fn scan_rows(info: &DevicesInfo) -> Vec<Row> {
    let mut out = Vec::new();
    let ant_ok = ant_problem(info).is_none();
    if chooser(info) {
        // The browser: its chooser lists the Bluetooth straps (a key press
        // or a tap is the gesture Web Bluetooth needs) ...
        out.push(match bluetooth_problem(info) {
            Some(mut r) => {
                r.label = "Bluetooth".into();
                r
            }
            None => {
                // The strap chosen is paired: the page shows it.
                let mut r = Row::action("Choose a Bluetooth strap", "");
                r.confirm = Some(Activate::RunOpen(
                    "hr.pair bluetooth".into(),
                    Page::HeartRate,
                ));
                r.value = Some("browser's list".into());
                r
            }
        });
        // ... and the page's ANT+ stick searches beside it.
        if ant_ok {
            out.push(scan_row(info, "ANT+ search"));
        }
    } else {
        out.push(scan_row(info, "Scan"));
        if let Some(r) = bluetooth_problem(info) {
            out.push(r);
        }
    }
    if let Some(r) = ant_problem(info) {
        out.push(r);
    }
    let found = sensors(info);
    for &i in &found {
        let e = &info.entries[i];
        let mut value = transport(e);
        if let Some(b) = info.hr.live(&e.id).and_then(|l| l.bpm) {
            value.push_str(&format!(", {b} bpm"));
        }
        if info.hr.paired.as_deref() == Some(e.id.as_str()) {
            value.push_str(", paired");
        }
        out.push(open_row(
            &short_label(&e.name, 24),
            Some(value),
            Page::HeartRateSensor(i),
        ));
    }
    if found.is_empty() {
        out.push(info_row(
            "No sensors yet",
            Some(
                if scanning(info).is_some() {
                    "looking ..."
                } else {
                    "wear it, then scan again"
                }
                .into(),
            ),
        ));
    }
    out
}

/// Scan / Stop / Scan again.
fn scan_row(info: &DevicesInfo, label: &str) -> Row {
    match scanning(info) {
        Some(left) => {
            let mut r = Row::action("Stop the scan", "hr.scan --stop");
            r.value = Some(format!("{left} s left"));
            r
        }
        None => {
            let again = if info.hr.scanned { "Scan again" } else { label };
            let mut r = Row::action(again, "hr.scan");
            r.value = Some(format!("{SCAN_SECONDS} s"));
            r
        }
    }
}

fn sensor_rows(e: &Entry, info: &DevicesInfo) -> Vec<Row> {
    let live = info.hr.live(&e.id);
    let ant = AntDeviceId::parse(&e.id);
    let mut out = vec![
        info_row(
            "Transport",
            Some(if ant.is_some() { "ANT+" } else { "Bluetooth" }.into()),
        ),
        match ant {
            // ANT+ gives no signal strength: its device number.
            Some(d) => info_row("Device number", Some(d.device_number.to_string())),
            None => info_row(
                "Signal",
                Some(e.rssi.map_or("-".into(), |r| format!("{r} dBm"))),
            ),
        },
        info_row(
            "Heart rate",
            Some(match (live.and_then(|l| l.bpm), ant) {
                (Some(_), _) => bpm_text(live),
                // Bluetooth straps advertise no heart rate: it shows once
                // paired (connected).
                (None, None) => "shows once paired".into(),
                (None, Some(_)) => "-".into(),
            }),
        ),
    ];
    if e.link != Link::Idle {
        out.push(info_row(
            "State",
            Some(short_label(state(e, live).text(), 40)),
        ));
    }
    if info.hr.paired.as_deref() == Some(e.id.as_str()) {
        out.push(open_row(
            "Paired",
            Some("yes: its page".into()),
            Page::HeartRate,
        ));
    } else {
        let line = match (&info.scan, ant) {
            // The browser reaches a Bluetooth strap through its chooser.
            (Scan::Chooser(_), None) if e.link == Link::Idle => "hr.pair bluetooth".to_owned(),
            _ => format!("hr.pair {}", e.id),
        };
        out.push(Row {
            label: "Pair this sensor".into(),
            value: info
                .hr
                .paired
                .as_ref()
                .map(|_| "replaces the paired one".into()),
            left: None,
            right: None,
            confirm: Some(Activate::RunOpen(line, Page::HeartRate)),
        });
    }
    out
}

/// The status line over the heart-rate pages.
pub fn status(page: Page, info: &DevicesInfo) -> String {
    let n = sensors(info).len();
    if let Some(left) = scanning(info) {
        return format!("Scanning ... {left} s left, {n} found");
    }
    if page == Page::HeartRateScan && info.hr.scanned && info.messages.is_empty() {
        return format!("Scan done: {n} found. Choose one to pair it");
    }
    match info.messages.last() {
        Some(m) => short_label(m, 56),
        None if page == Page::HeartRate && info.hr.paired.is_none() => {
            "No sensor paired: Discover finds ANT+ and Bluetooth straps".into()
        }
        None => String::new(),
    }
}

/// The browser's pairing (this site's storage, `ocw.hr`): the sensor's id
/// and *Reconnect at start*, as `id<TAB>1` (the desktop keeps both in
/// `ocw.toml [devices]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HrPairing {
    pub id: Option<String>,
    pub reconnect: bool,
}

impl Default for HrPairing {
    fn default() -> Self {
        Self {
            id: None,
            reconnect: true,
        }
    }
}

impl HrPairing {
    /// The page's storage key.
    pub const STORAGE_KEY: &'static str = "ocw.hr";

    pub fn parse(text: &str) -> Self {
        let mut f = text.trim_end_matches(['\n', '\r']).splitn(2, '\t');
        let id = f
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let reconnect = f.next().map(str::trim) != Some("0");
        Self { id, reconnect }
    }

    pub fn to_text(&self) -> String {
        format!(
            "{}\t{}\n",
            self.id.as_deref().unwrap_or("").replace(['\t', '\n'], " "),
            if self.reconnect { 1 } else { 0 }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::devices::WebUsbInfo;

    fn entry(id: &str, name: &str, rssi: Option<i16>, link: Link) -> Entry {
        Entry {
            id: id.into(),
            name: name.into(),
            role: Role::HeartRate,
            rssi,
            link,
            remembered: false,
            heart_rate: None,
            cadence: None,
            reading: None,
            calibration: None,
            trainer: None,
        }
    }

    const ANT_STRAP: &str = "ant:120:23456:1";
    const BLE_STRAP: &str = "hci0/dev_00_00_00_00_00_02";

    fn ant_ready() -> AntInfo {
        AntInfo {
            state: "ANT USB-m stick, ready".into(),
            key_set: true,
            stick: true,
            ..Default::default()
        }
    }

    /// The desktop while it scans: an ANT+ strap (preview) and a Bluetooth
    /// one, next to a trainer.
    fn mixed() -> DevicesInfo {
        let mut kickr = entry(
            "hci0/dev_00_00_00_00_00_01",
            "Wahoo KICKR 0001",
            Some(-61),
            Link::Idle,
        );
        kickr.role = Role::Trainer;
        DevicesInfo {
            scan: Scan::Scanning { left_s: 7 },
            entries: vec![
                kickr,
                entry(ANT_STRAP, "ANT+ heart rate 23456", Some(-48), Link::Idle),
                entry(BLE_STRAP, "Made-up HR 0002", Some(-58), Link::Idle),
            ],
            ant: Some(ant_ready()),
            hr: HrInfo {
                live: vec![HrLive {
                    id: ANT_STRAP.into(),
                    bpm: Some(72),
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn labels(r: &[Row]) -> Vec<&str> {
        r.iter().map(|r| r.label.as_str()).collect()
    }

    fn row<'a>(r: &'a [Row], label: &str) -> &'a Row {
        r.iter()
            .find(|r| r.label == label)
            .unwrap_or_else(|| panic!("{label} in {:?}", labels(r)))
    }

    #[test]
    fn discovery_lists_ant_and_bluetooth_sensors_together() {
        let info = mixed();
        assert_eq!(sensors(&info), [1, 2], "the trainer is not listed");
        let r = rows(Page::HeartRateScan, &info);
        assert_eq!(
            labels(&r),
            ["Stop the scan", "ANT+ heart rate 23456", "Made-up HR 0002"]
        );
        assert_eq!(r[0].value.as_deref(), Some("7 s left"));
        assert_eq!(
            r[0].confirm,
            Some(Activate::Command("hr.scan --stop".into()))
        );
        // ANT+: the device number (no signal strength) and the scan's
        // preview; Bluetooth: its signal.
        assert_eq!(r[1].value.as_deref(), Some("ANT+ 23456, 72 bpm"));
        assert_eq!(r[2].value.as_deref(), Some("Bluetooth -58 dBm"));
        assert_eq!(r[1].confirm, Some(Activate::Open(Page::HeartRateSensor(1))));
        assert_eq!(
            status(Page::HeartRateScan, &info),
            "Scanning ... 7 s left, 2 found"
        );
    }

    #[test]
    fn the_scan_times_out_and_offers_scan_again() {
        let mut info = mixed();
        info.scan = Scan::Idle;
        info.entries.truncate(1);
        let r = rows(Page::HeartRateScan, &info);
        assert_eq!(labels(&r), ["Scan", "No sensors yet"]);
        assert_eq!(r[1].value.as_deref(), Some("wear it, then scan again"));
        info.hr.scanned = true;
        let r = rows(Page::HeartRateScan, &info);
        assert_eq!(r[0].label, "Scan again");
        assert_eq!(r[0].value.as_deref(), Some("10 s"));
        assert_eq!(r[0].confirm, Some(Activate::Command("hr.scan".into())));
        assert_eq!(
            status(Page::HeartRateScan, &info),
            "Scan done: 0 found. Choose one to pair it"
        );
    }

    #[test]
    fn a_found_sensor_pairs_and_shows_its_number_or_signal() {
        let info = mixed();
        let r = rows(Page::HeartRateSensor(1), &info);
        assert_eq!(
            labels(&r),
            [
                "Transport",
                "Device number",
                "Heart rate",
                "Pair this sensor"
            ]
        );
        assert_eq!(row(&r, "Device number").value.as_deref(), Some("23456"));
        assert_eq!(
            row(&r, "Heart rate").value.as_deref(),
            Some("72 bpm (scan)")
        );
        assert_eq!(
            row(&r, "Pair this sensor").confirm,
            Some(Activate::RunOpen(
                format!("hr.pair {ANT_STRAP}"),
                Page::HeartRate
            ))
        );
        let r = rows(Page::HeartRateSensor(2), &info);
        assert_eq!(row(&r, "Signal").value.as_deref(), Some("-58 dBm"));
        assert_eq!(
            row(&r, "Heart rate").value.as_deref(),
            Some("shows once paired")
        );
        // Not a heart-rate sensor: no page.
        assert!(rows(Page::HeartRateSensor(0), &info).is_empty());
    }

    #[test]
    fn the_paired_sensor_page_shows_state_battery_and_live_heart_rate() {
        let mut info = mixed();
        info.scan = Scan::Idle;
        info.entries[1].link = Link::Connected("heart-rate sensor (ANT+)".into());
        info.hr.paired = Some(ANT_STRAP.into());
        info.hr.live = vec![HrLive {
            id: ANT_STRAP.into(),
            bpm: Some(142),
            seen_s: Some(1),
            battery: Some(80),
            waiting_s: None,
        }];
        let r = rows(Page::HeartRate, &info);
        assert_eq!(
            labels(&r),
            [
                "ANT+ heart rate 23456",
                "State",
                "Heart rate",
                "Pair a different sensor",
                "Reconnect at start",
                "Forget sensor"
            ]
        );
        assert!(
            r.len() < crate::menu::model::MAX_ITEMS,
            "one page with Back"
        );
        assert_eq!(r[0].value.as_deref(), Some("ANT+ 23456"));
        assert_eq!(r[1].value.as_deref(), Some("connected, battery 80 %"));
        assert_eq!(r[2].value.as_deref(), Some("142 bpm, 1 s ago"));
        assert_eq!(
            r[3].confirm,
            Some(Activate::RunOpen("hr.scan".into(), Page::HeartRateScan))
        );
        assert_eq!(r[4].value.as_deref(), Some("yes"));
        assert_eq!(
            r[4].confirm,
            Some(Activate::Command("hr.reconnect off".into()))
        );
        assert_eq!(r[5].confirm, Some(Activate::Command("hr.forget".into())));
        // The Devices page's Heart rate row: name, state, bpm now.
        assert_eq!(role_summary(&info), "ANT+ heart ra..., connected, 142 bpm");
        // A low battery: the warning on the page and in the row.
        info.hr.live[0].battery = Some(12);
        assert_eq!(
            rows(Page::HeartRate, &info)[1].value.as_deref(),
            Some("connected, battery 12 %, low: charge it")
        );
        assert!(role_summary(&info).ends_with("142 bpm, battery low"));
        info.hr.live[0].battery = Some(80);
        // Silent for longer than LOST_AFTER_S: lost; the link dropped: lost.
        info.hr.live[0].seen_s = Some(LOST_AFTER_S + 1);
        assert_eq!(
            rows(Page::HeartRate, &info)[1].value.as_deref(),
            Some("lost, searching ..., battery 80 %")
        );
        info.entries[1].link = Link::Reconnecting;
        info.hr.live[0].seen_s = Some(1);
        assert_eq!(state(&info.entries[1], info.hr.live.first()), HrState::Lost);
        // Reconnect at start off and not connected: Enter connects it.
        info.entries[1].link = Link::Idle;
        info.hr.reconnect = false;
        let r = rows(Page::HeartRate, &info);
        assert_eq!(
            r[1].confirm,
            Some(Activate::Command(format!("hr.pair {ANT_STRAP}")))
        );
        assert_eq!(r[4].value.as_deref(), Some("no"));
        assert_eq!(
            r[4].confirm,
            Some(Activate::Command("hr.reconnect on".into()))
        );
    }

    #[test]
    fn a_new_connection_searches_then_times_out_without_a_signal() {
        let e = entry(BLE_STRAP, "Made-up HR", None, Link::Connecting);
        let mut l = HrLive {
            id: BLE_STRAP.into(),
            waiting_s: Some(3),
            ..Default::default()
        };
        assert_eq!(state(&e, Some(&l)), HrState::Searching);
        l.waiting_s = Some(PAIR_TIMEOUT_S);
        assert_eq!(state(&e, Some(&l)), HrState::NoSignal);
        let connected = entry(BLE_STRAP, "Made-up HR", None, Link::Connected("hr".into()));
        assert_eq!(state(&connected, Some(&l)), HrState::NoSignal);
        l.bpm = Some(60);
        l.seen_s = Some(0);
        assert_eq!(state(&connected, Some(&l)), HrState::Connected);
    }

    #[test]
    fn without_key_stick_or_bluetooth_the_page_says_so() {
        // No key: the row opens Devices -> ANT+ and points at the README.
        let mut info = DevicesInfo {
            ant: Some(AntInfo {
                key_set: false,
                ..ant_ready()
            }),
            ..Default::default()
        };
        let r = rows(Page::HeartRate, &info);
        assert_eq!(r[0].label, "Discover sensors");
        assert_eq!(r[0].value.as_deref(), Some("Bluetooth"));
        let ant = row(&r, "ANT+");
        assert_eq!(ant.value.as_deref(), Some("network key needed (README)"));
        assert_eq!(ant.confirm, Some(Activate::Open(Page::Ant)));
        // No stick.
        info.ant = Some(AntInfo {
            stick: false,
            ..ant_ready()
        });
        let r = rows(Page::HeartRateScan, &info);
        assert!(row(&r, "ANT+").value.as_deref() == Some("no USB stick (README)"));
        // No Bluetooth adapter either: nothing to search with, said.
        info.hr.bluetooth = Some("no Bluetooth adapter".into());
        let r = rows(Page::HeartRate, &info);
        assert_eq!(r[0].value.as_deref(), Some("nothing to search with"));
        assert_eq!(row(&r, "Bluetooth").confirm, Some(Activate::Disabled));
        // --no-ant.
        info.ant = None;
        assert_eq!(
            row(&rows(Page::HeartRate, &info), "ANT+").value.as_deref(),
            Some("off in this app (--no-ant)")
        );
        // Everything there: ready.
        info.ant = Some(ant_ready());
        info.hr.bluetooth = None;
        let r = rows(Page::HeartRate, &info);
        assert_eq!(r[0].value.as_deref(), Some("ANT+ and Bluetooth"));
        assert_eq!(row(&r, "ANT+").value.as_deref(), Some("ready"));
        assert_eq!(row(&r, "Heart rate now").value.as_deref(), Some("none"));
    }

    #[test]
    fn the_browser_has_its_chooser_and_ant_over_web_usb_or_says_why_not() {
        // Safari / iOS: no Web Bluetooth, no WebUSB – both said, not hidden.
        let mut info = DevicesInfo {
            scan: Scan::Chooser(Some("no Web Bluetooth in this browser".into())),
            ant: Some(AntInfo {
                web: Some(WebUsbInfo {
                    supported: false,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            hr: HrInfo {
                bluetooth: Some(NO_WEB_BLUETOOTH.into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let r = rows(Page::HeartRateScan, &info);
        assert_eq!(labels(&r), ["Bluetooth", "ANT+", "No sensors yet"]);
        assert_eq!(r[0].value.as_deref(), Some(NO_WEB_BLUETOOTH));
        assert_eq!(r[1].value.as_deref(), Some("no WebUSB here: Chrome, Edge"));
        // Chrome with a stick: the chooser and the ANT+ search side by side.
        info.hr.bluetooth = None;
        info.scan = Scan::Chooser(None);
        info.ant = Some(AntInfo {
            web: Some(WebUsbInfo {
                supported: true,
                granted: true,
                ..Default::default()
            }),
            ..ant_ready()
        });
        let r = rows(Page::HeartRateScan, &info);
        assert_eq!(
            labels(&r),
            ["Choose a Bluetooth strap", "ANT+ search", "No sensors yet"]
        );
        assert_eq!(
            r[0].confirm,
            Some(Activate::RunOpen(
                "hr.pair bluetooth".into(),
                Page::HeartRate
            ))
        );
        // Chrome without a stick yet: add it.
        info.ant.as_mut().unwrap().web.as_mut().unwrap().granted = false;
        let r = rows(Page::HeartRateScan, &info);
        assert_eq!(
            row(&r, "ANT+: add the USB stick").confirm,
            Some(Activate::Command("ant.stick.add".into()))
        );
    }

    #[test]
    fn the_heart_rate_source_is_shown_without_a_paired_sensor() {
        let mut info = mixed();
        info.entries[0].link = Link::Connected("FTMS".into());
        info.hr.source = Some("Wahoo KICKR 0001".into());
        info.hr.live.push(HrLive {
            id: "hci0/dev_00_00_00_00_00_01".into(),
            bpm: Some(121),
            seen_s: Some(0),
            ..Default::default()
        });
        assert_eq!(
            row(&rows(Page::HeartRate, &info), "Heart rate now")
                .value
                .as_deref(),
            Some("from Wahoo KICKR 0001, 121 bpm")
        );
    }

    #[test]
    fn the_browser_pairing_round_trips() {
        let p = HrPairing {
            id: Some("bW9jayBzdHJhcA==".into()),
            reconnect: false,
        };
        assert_eq!(HrPairing::parse(&p.to_text()), p);
        assert_eq!(HrPairing::parse(""), HrPairing::default());
        assert!(HrPairing::default().reconnect);
        assert_eq!(
            HrPairing::parse("ant:120:23456:1\n").id.as_deref(),
            Some("ant:120:23456:1")
        );
    }
}
