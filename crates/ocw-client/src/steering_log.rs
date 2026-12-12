//! The steering debug log (spec 5.2.1 *Steering debug log*): while it is
//! on (setting `debug.steering_log`, console `steering.log on|off|status`,
//! `ocw-desktop --steering-log`) the app writes one JSON line per frame,
//! at most [`TICK_HZ`] a second, with what the steering does – the
//! source, the steering plate's raw and corrected angles, the intent sent
//! to the server, the own rider as predicted and as last confirmed by the
//! server – and one line per event (junction choices and locks, the
//! plate's link and device changes, gaps in its readings).
//!
//! This module is pure and wasm-safe: the line format ([`Tick`],
//! [`header_line`], [`event_line`]), what the client notes for the log
//! ([`Tap`]), the sample-rate meter ([`RateMeter`]), and the rotation's
//! rules ([`file_name`], [`prune`]). The native [`writer`] appends the
//! lines on a background thread to
//! `<data dir>/ocw/logs/steering-YYYYMMDD-HHMMSS.jsonl` (UTC), at most
//! [`MAX_FILE_BYTES`] a file, the last [`KEEP_FILES`] kept, flushed every
//! [`FLUSH_S`] so `tail -F` shows it live.
//!
//! The tick line's keys (all numbers SI unless named; `null` = unknown):
//!
//! | key | what |
//! |---|---|
//! | `k` | `"tick"` |
//! | `wall` | wall clock, Unix ms |
//! | `t` | app time (s since the start) |
//! | `game` | the server's game time (s), `null` before the first snapshot |
//! | `src` | who steers: `sterzo`, `keys`, `pad`, `touch`, `lean` (console / other lean steering), `auto` (autodrive) |
//! | `link` | the plate's link: `off`, `live`, `holding`, `lost` |
//! | `raw` | the plate's last angle as it sent it (the BLE value: an `f32` LE in degrees, negative = left) |
//! | `bar` | `raw` minus the centre (degrees) |
//! | `centre` | the centre used now (calibrated, auto centre or drift; degrees) |
//! | `cal` | a calibration is stored for the plate |
//! | `filt` | the smoothed raw angle (~60 ms, degrees) |
//! | `wheel` | the front-wheel angle δ after calibration, dead zone, sensitivity and invert (degrees) |
//! | `n`, `max_dt` | plate readings since the last line, the longest time between two (s, device time) |
//! | `hz` | plate readings in the last second |
//! | `lean` | the lean asked for (rad, positive = right), `null` in autodrive |
//! | `target` | autodrive's line offset (m), `null` in lean steering |
//! | `intent` | the last steering intent sent: `lean` (lean steering), `mrad`, `cm`, `wild`, `seq`, `age` (s since sent) |
//! | `pred` | the predicted own rider: `lat` (m from the centreline), `head` (rad to the road), `v` (m/s), `d` (path m), `curv` (1/m) |
//! | `srv` | the last state the server confirmed (same keys and `tick`), `null` before one |
//! | `err` | the last reconciliation's distance error (m) |
//! | `edge`, `fwd` | the road-graph edge under the predicted rider and its direction (free ride) |
//! | `wild`, `auto`, `held` | wild mode, autodrive, the menu holds the steering |
//! | `free`, `route`, `off_route` | a free ride, a route loaded, off the route (`null`: no route) |
//! | `limit` | the lateral limit at the rider (m) |
//! | `calib` | the guided calibration runs (the ride steers straight) |

use std::fmt::Write as _;

/// The setting (spec 3.2.4: with its commented example).
pub const SETTING: &str = "debug.steering_log";
/// Lines a second at most (one per frame up to this).
pub const TICK_HZ: f64 = 50.0;
/// A file is closed and a new one started beyond this size (bytes).
pub const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// The newest files kept (the older ones are deleted).
pub const KEEP_FILES: usize = 5;
/// The writer flushes at least this often (s).
pub const FLUSH_S: f64 = 0.25;
/// A plate gap: no reading for longer than this (s).
pub const GAP_S: f64 = 0.2;
/// Events kept for the log between two lines at most (the rest counted).
pub const MAX_EVENTS: usize = 256;
/// The file names' prefix and suffix.
pub const PREFIX: &str = "steering-";
pub const SUFFIX: &str = ".jsonl";

/// Who steers the own rider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteerSource {
    /// A steering plate (the Elite Sterzo Smart, spec 3.4.3).
    Sterzo,
    /// The steering keys (or buttons bound to them).
    Keys,
    /// A gamepad's stick.
    Pad,
    /// The touch zones.
    Touch,
    /// Lean steering from elsewhere (the console's `steer` / `lean`).
    Lean,
    /// Autodrive.
    Auto,
}

impl SteerSource {
    pub fn word(self) -> &'static str {
        match self {
            Self::Sterzo => "sterzo",
            Self::Keys => "keys",
            Self::Pad => "pad",
            Self::Touch => "touch",
            Self::Lean => "lean",
            Self::Auto => "auto",
        }
    }
}

/// An event for the log.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// `junction`, `device`, `link`, `gap`, `path`, …
    pub what: &'static str,
    pub text: String,
    /// The device's signal (dBm), for device events.
    pub rssi: Option<i16>,
    /// A number that goes with it (a gap's length in s).
    pub value: Option<f64>,
}

/// What the client notes for the log: kept only while the log is on.
#[derive(Debug, Clone, Default)]
pub struct Tap {
    on: bool,
    events: Vec<Event>,
    dropped: u32,
    /// The last manual steering input (keys, pad, touch).
    manual: Option<SteerSource>,
    /// The steering plate's name (from the Devices layer).
    device: Option<String>,
}

impl Tap {
    pub fn set_on(&mut self, on: bool) {
        self.on = on;
        if !on {
            self.events.clear();
            self.dropped = 0;
        }
    }

    pub fn on(&self) -> bool {
        self.on
    }

    /// Notes an event (nothing while off; at most [`MAX_EVENTS`] kept).
    pub fn event(&mut self, what: &'static str, text: impl Into<String>) {
        self.push(Event {
            what,
            text: text.into(),
            rssi: None,
            value: None,
        });
    }

    pub fn push(&mut self, e: Event) {
        if !self.on {
            return;
        }
        if self.events.len() >= MAX_EVENTS {
            self.dropped += 1;
            return;
        }
        self.events.push(e);
    }

    /// The events since the last call, and how many were dropped.
    pub fn take(&mut self) -> (Vec<Event>, u32) {
        (
            std::mem::take(&mut self.events),
            std::mem::take(&mut self.dropped),
        )
    }

    pub fn note_manual(&mut self, src: SteerSource) {
        self.manual = Some(src);
    }

    pub fn manual(&self) -> Option<SteerSource> {
        self.manual
    }

    pub fn set_device(&mut self, name: Option<String>) {
        self.device = name;
    }

    pub fn device(&self) -> Option<&str> {
        self.device.as_deref()
    }
}

/// A rider's state for the line.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RiderLine {
    pub lat: f64,
    pub head: f64,
    pub v: f64,
    pub d: f64,
    pub curv: f64,
}

impl RiderLine {
    pub fn of(s: &ocw_sim::RiderState) -> Self {
        Self {
            lat: s.lateral_offset,
            head: s.heading,
            v: s.speed,
            d: s.distance,
            curv: s.turn_curvature,
        }
    }
}

/// The last steering intent sent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IntentLine {
    pub lean_steering: bool,
    pub lean_mrad: i32,
    pub target_cm: i32,
    pub wild: bool,
    pub seq: u32,
    /// Seconds since it was sent.
    pub age_s: f64,
}

/// One tick line (see the module's table).
#[derive(Debug, Clone, PartialEq)]
pub struct Tick {
    pub wall_ms: i64,
    pub t: f64,
    pub game: Option<f64>,
    pub src: SteerSource,
    pub link: &'static str,
    pub raw: Option<f64>,
    pub centre: f64,
    pub calibrated: bool,
    pub filt: Option<f64>,
    pub wheel: f64,
    pub n: u32,
    pub max_dt: f64,
    pub hz: f64,
    pub lean: Option<f64>,
    pub target: Option<f64>,
    pub intent: Option<IntentLine>,
    pub pred: RiderLine,
    pub srv: Option<(RiderLine, u64)>,
    pub err: f64,
    pub edge: Option<(usize, bool)>,
    pub wild: bool,
    pub auto: bool,
    pub held: bool,
    pub free: bool,
    pub route: bool,
    pub off_route: Option<bool>,
    pub limit: f64,
    pub calibrating: bool,
}

/// A number with `dp` decimals, `null` when not finite.
fn num(out: &mut String, v: f64, dp: usize) {
    if v.is_finite() {
        let _ = write!(out, "{v:.dp$}");
    } else {
        out.push_str("null");
    }
}

fn opt(out: &mut String, v: Option<f64>, dp: usize) {
    match v {
        Some(v) => num(out, v, dp),
        None => out.push_str("null"),
    }
}

fn boolean(out: &mut String, b: bool) {
    out.push_str(if b { "true" } else { "false" });
}

fn rider(out: &mut String, r: &RiderLine) {
    out.push_str("{\"lat\":");
    num(out, r.lat, 3);
    out.push_str(",\"head\":");
    num(out, r.head, 4);
    out.push_str(",\"v\":");
    num(out, r.v, 3);
    out.push_str(",\"d\":");
    num(out, r.d, 2);
    out.push_str(",\"curv\":");
    num(out, r.curv, 5);
}

impl Tick {
    /// Appends the line (no newline) to `out` – written by hand into a
    /// reused buffer: no allocation per line once the buffer has grown.
    pub fn write_json(&self, out: &mut String) {
        out.push_str("{\"k\":\"tick\",\"wall\":");
        let _ = write!(out, "{}", self.wall_ms);
        out.push_str(",\"t\":");
        num(out, self.t, 3);
        out.push_str(",\"game\":");
        opt(out, self.game, 3);
        out.push_str(",\"src\":\"");
        out.push_str(self.src.word());
        out.push_str("\",\"link\":\"");
        out.push_str(self.link);
        out.push_str("\",\"raw\":");
        opt(out, self.raw, 3);
        out.push_str(",\"bar\":");
        opt(out, self.raw.map(|r| r - self.centre), 3);
        out.push_str(",\"centre\":");
        num(out, self.centre, 3);
        out.push_str(",\"cal\":");
        boolean(out, self.calibrated);
        out.push_str(",\"filt\":");
        opt(out, self.filt, 3);
        out.push_str(",\"wheel\":");
        num(out, self.wheel, 3);
        let _ = write!(out, ",\"n\":{}", self.n);
        out.push_str(",\"max_dt\":");
        num(out, self.max_dt, 3);
        out.push_str(",\"hz\":");
        num(out, self.hz, 1);
        out.push_str(",\"lean\":");
        opt(out, self.lean, 4);
        out.push_str(",\"target\":");
        opt(out, self.target, 3);
        out.push_str(",\"intent\":");
        match &self.intent {
            Some(i) => {
                out.push_str("{\"lean\":");
                boolean(out, i.lean_steering);
                let _ = write!(
                    out,
                    ",\"mrad\":{},\"cm\":{},\"wild\":",
                    i.lean_mrad, i.target_cm
                );
                boolean(out, i.wild);
                let _ = write!(out, ",\"seq\":{},\"age\":", i.seq);
                num(out, i.age_s, 3);
                out.push('}');
            }
            None => out.push_str("null"),
        }
        out.push_str(",\"pred\":");
        rider(out, &self.pred);
        out.push('}');
        out.push_str(",\"srv\":");
        match &self.srv {
            Some((r, tick)) => {
                rider(out, r);
                let _ = write!(out, ",\"tick\":{tick}}}");
            }
            None => out.push_str("null"),
        }
        out.push_str(",\"err\":");
        num(out, self.err, 3);
        match self.edge {
            Some((e, fwd)) => {
                let _ = write!(out, ",\"edge\":{e},\"fwd\":");
                boolean(out, fwd);
            }
            None => out.push_str(",\"edge\":null,\"fwd\":null"),
        }
        out.push_str(",\"wild\":");
        boolean(out, self.wild);
        out.push_str(",\"auto\":");
        boolean(out, self.auto);
        out.push_str(",\"held\":");
        boolean(out, self.held);
        out.push_str(",\"free\":");
        boolean(out, self.free);
        out.push_str(",\"route\":");
        boolean(out, self.route);
        out.push_str(",\"off_route\":");
        match self.off_route {
            Some(b) => boolean(out, b),
            None => out.push_str("null"),
        }
        out.push_str(",\"limit\":");
        num(out, self.limit, 3);
        out.push_str(",\"calib\":");
        boolean(out, self.calibrating);
        out.push('}');
    }

    /// The line as a new string (tests, the browser's ring).
    pub fn to_json(&self) -> String {
        let mut s = String::with_capacity(640);
        self.write_json(&mut s);
        s
    }
}

/// The first line of every file: what the log is about.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Header {
    pub wall_ms: i64,
    pub t: f64,
    /// The app and its version ("ocw-desktop 0.2.10").
    pub app: String,
    pub device: Option<String>,
    pub serial: Option<String>,
    pub battery_pct: Option<u8>,
    pub unlocked: bool,
    pub sensitivity_pct: f64,
    pub dead_zone_deg: f64,
    pub invert: bool,
    pub calibrations: String,
    /// The world / route ridden.
    pub course: String,
    pub free_ride: bool,
    pub wild: bool,
    pub autodrive: bool,
    /// The constants of the angle → lean chain (spec 3.4.3).
    pub wheelbase_m: f64,
    pub max_lateral_g: f64,
    pub full_lock_deg: f64,
}

/// The header line (no newline).
pub fn header_line(h: &Header) -> String {
    serde_json::json!({
        "k": "start",
        "wall": h.wall_ms,
        "t": h.t,
        "app": h.app,
        "device": h.device,
        "serial": h.serial,
        "battery": h.battery_pct,
        "unlocked": h.unlocked,
        "settings": {
            "sensitivity": h.sensitivity_pct,
            "dead_zone": h.dead_zone_deg,
            "invert": h.invert,
            "calibrations": h.calibrations,
        },
        "course": h.course,
        "free_ride": h.free_ride,
        "wild": h.wild,
        "autodrive": h.autodrive,
        "chain": {
            "wheelbase_m": h.wheelbase_m,
            "max_lateral_g": h.max_lateral_g,
            "full_lock_deg": h.full_lock_deg,
            "tick_hz": TICK_HZ,
            "gap_s": GAP_S,
        },
    })
    .to_string()
}

/// An event line (no newline).
pub fn event_line(wall_ms: i64, t: f64, e: &Event) -> String {
    let mut v = serde_json::json!({
        "k": "event",
        "wall": wall_ms,
        "t": (t * 1000.0).round() / 1000.0,
        "what": e.what,
        "text": e.text,
    });
    if let Some(r) = e.rssi {
        v["rssi"] = r.into();
    }
    if let Some(x) = e.value.filter(|x| x.is_finite()) {
        v["value"] = ((x * 1000.0).round() / 1000.0).into();
    }
    v.to_string()
}

/// The plate's readings per second over the last whole second.
#[derive(Debug, Clone, Copy, Default)]
pub struct RateMeter {
    window_start: Option<f64>,
    count: u32,
    hz: f64,
}

impl RateMeter {
    /// `n` readings arrived by app time `now_s`; the rate of the last
    /// whole second.
    pub fn feed(&mut self, n: u32, now_s: f64) -> f64 {
        let start = *self.window_start.get_or_insert(now_s);
        self.count += n;
        let span = now_s - start;
        if span >= 1.0 {
            self.hz = f64::from(self.count) / span;
            self.count = 0;
            self.window_start = Some(now_s);
        }
        self.hz
    }
}

/// The wall clock in Unix ms (wasm-safe).
pub fn wall_ms() -> i64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// `YYYYMMDD-HHMMSS` (UTC) of Unix seconds.
pub fn stamp(unix_s: i64) -> String {
    let days = unix_s.div_euclid(86_400);
    let secs = unix_s.rem_euclid(86_400);
    // Civil from days (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

/// A log file's name: `steering-STAMP.jsonl`, or `steering-STAMP-N.jsonl`
/// for the `n`-th file of the same second (n ≥ 2).
pub fn file_name(stamp: &str, n: u32) -> String {
    if n <= 1 {
        format!("{PREFIX}{stamp}{SUFFIX}")
    } else {
        format!("{PREFIX}{stamp}-{n}{SUFFIX}")
    }
}

/// A log file's order (its stamp and number), `None` for other files.
pub fn order_of(name: &str) -> Option<(String, u32)> {
    let mid = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    let (stamp, n) = match mid.get(15..) {
        Some("") => (mid, 1),
        Some(rest) => (&mid[..15], rest.strip_prefix('-')?.parse().ok()?),
        None => return None,
    };
    let ok = stamp.len() == 15
        && stamp.as_bytes()[8] == b'-'
        && stamp
            .bytes()
            .enumerate()
            .all(|(i, b)| i == 8 || b.is_ascii_digit());
    ok.then(|| (stamp.to_owned(), n))
}

/// Of the files `names` in the log folder, the log files to delete so
/// that the newest `keep` stay (other files are never touched).
pub fn prune(names: &[String], keep: usize) -> Vec<String> {
    let mut logs: Vec<((String, u32), &String)> = names
        .iter()
        .filter_map(|n| Some((order_of(n)?, n)))
        .collect();
    logs.sort();
    let extra = logs.len().saturating_sub(keep);
    logs.into_iter()
        .take(extra)
        .map(|(_, n)| n.clone())
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
pub mod writer;

#[cfg(test)]
mod tests;
