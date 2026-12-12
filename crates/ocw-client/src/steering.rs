//! Steering with a steering plate (spec 3.4.3, 5.2.1 *Steering plate*):
//! the Elite Sterzo Smart's bar angle turned into the rider's lean, pure
//! and wasm-safe (no Bevy, no clock of its own).
//!
//! The chain, per sample:
//! raw angle → smoothing (~60 ms) → minus the centre (stored by
//! calibration, corrected at each connect and by slow drift) → each side
//! scaled to [`FULL_LOCK_DEG`] by its own calibrated full lock → dead
//! zone (soft edge) → sensitivity → invert = the front-wheel angle δ;
//! with the speed v: κ = tan(δ) / L, lean φ = atan(v² κ / g), the sideways
//! acceleration capped at [`MAX_LATERAL_G`]. The lean goes through the
//! existing lean steering (`SteerIntent.lean_mrad`, 5.2.1): the server's
//! physics rides κ = g·tan(φ)/v² – exactly the curve δ asks for.
//!
//! [`Steerer`] keeps the plate's state (connected, battery, serial, the
//! calibrations per serial, the guided calibration's [`Wizard`]); the app
//! feeds it [`DeviceEvent`]s and asks it each frame for the angle
//! ([`Steerer::output`]). [`ExitGesture`] turns a held steer into a
//! junction choice (2.2.1 with a plate: exits are taken by steering into
//! them).

use std::collections::{BTreeMap, VecDeque};

use ocw_devices::{DeviceEvent, SteererInfo};

/// The wheelbase the bar angle is turned into a curve with (m).
pub const WHEELBASE_M: f64 = 1.0;
/// The largest sideways acceleration the plate may ask for (g).
pub const MAX_LATERAL_G: f64 = 0.6;
/// A calibrated side's full lock is scaled to this angle (degrees; the
/// measured plate: −32.5 … −33° left, +34.0 … +34.4° right).
pub const FULL_LOCK_DEG: f64 = 33.5;
/// Sensitivity range and default (percent; 100 = realistic).
pub const SENSITIVITY_MIN: i64 = 50;
pub const SENSITIVITY_MAX: i64 = 200;
pub const SENSITIVITY_DEFAULT: i64 = 100;
/// The dead zone's default and largest value (degrees).
pub const DEAD_ZONE_DEFAULT_DEG: f64 = 2.5;
pub const DEAD_ZONE_MAX_DEG: f64 = 6.0;
/// The smoothing's time constant (s; about two samples at 33 Hz).
pub const SMOOTHING_S: f64 = 0.06;
/// No sample for this long: the last angle is held (s) ...
pub const STALE_S: f64 = 0.5;
/// ... for this long more, then the bars count as straight and the
/// steering as lost (s).
pub const HOLD_S: f64 = 1.0;
/// Still: the bars moved less than this within [`STILL_SPAN_S`] (degrees).
pub const STILL_DEG: f64 = 0.5;
/// The window stillness is judged over (s).
pub const STILL_SPAN_S: f64 = 0.5;
/// A calibration step holds this long (s).
pub const STEP_HOLD_S: f64 = 2.0;
/// Each side's full lock must be at least this far from the centre.
pub const MIN_SIDE_DEG: f64 = 15.0;
/// The calibrated centre must be within this of the plate's zero.
pub const MAX_CENTRE_DEG: f64 = 8.0;
/// Auto centre: still this long after a connect (s) ...
pub const AUTO_CENTRE_STILL_S: f64 = 1.0;
/// ... and within this of the stored centre (degrees).
pub const AUTO_CENTRE_MAX_DEG: f64 = 4.0;
/// Drift correction: the bars within this of the centre (degrees) ...
pub const DRIFT_BAND_DEG: f64 = 4.0;
/// ... for this long (s) ...
pub const DRIFT_S: f64 = 5.0;
/// ... move the centre this share toward their mean.
pub const DRIFT_SHARE: f64 = 0.1;
/// The battery warning below this (percent).
pub const LOW_BATTERY_PCT: u8 = 20;
/// A junction exit is chosen by a steer of at least this (δ, degrees) ...
pub const EXIT_STEER_DEG: f64 = 4.0;
/// ... held this long (s); the next one after the bars came back within
/// [`EXIT_REARM_DEG`].
pub const EXIT_HOLD_S: f64 = 0.25;
pub const EXIT_REARM_DEG: f64 = 1.5;

/// The setting keys (spec 3.2.4: each has a commented example).
pub const SETTING_SENSITIVITY: &str = "steering.sensitivity";
pub const SETTING_DEAD_ZONE: &str = "steering.dead_zone";
pub const SETTING_INVERT: &str = "steering.invert";
pub const SETTING_CALIBRATIONS: &str = "steering.calibrations";

/// The dead zone's choices (degrees, as the setting's words).
pub const DEAD_ZONE_CHOICES: [&str; 13] = [
    "0", "0.5", "1", "1.5", "2", "2.5", "3", "3.5", "4", "4.5", "5", "5.5", "6",
];

const G: f64 = 9.81;

/// The rider's steering settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SteerSettings {
    /// Percent, [`SENSITIVITY_MIN`] … [`SENSITIVITY_MAX`].
    pub sensitivity_pct: f64,
    /// Degrees, 0 … [`DEAD_ZONE_MAX_DEG`].
    pub dead_zone_deg: f64,
    pub invert: bool,
}

impl Default for SteerSettings {
    fn default() -> Self {
        Self {
            sensitivity_pct: SENSITIVITY_DEFAULT as f64,
            dead_zone_deg: DEAD_ZONE_DEFAULT_DEG,
            invert: false,
        }
    }
}

impl SteerSettings {
    /// Kept within their ranges.
    pub fn clamped(self) -> Self {
        Self {
            sensitivity_pct: self
                .sensitivity_pct
                .clamp(SENSITIVITY_MIN as f64, SENSITIVITY_MAX as f64),
            dead_zone_deg: self.dead_zone_deg.clamp(0.0, DEAD_ZONE_MAX_DEG),
            invert: self.invert,
        }
    }
}

/// A plate's calibration: the raw angles of straight, full left and full
/// right (degrees).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Calibration {
    pub centre_deg: f64,
    pub left_deg: f64,
    pub right_deg: f64,
}

impl Calibration {
    /// Checks the rules (spec 3.4.3: each side ≥ 15° from the centre, the
    /// centre within ±8°).
    pub fn validate(centre: f64, left: f64, right: f64) -> Result<Self, String> {
        if centre.abs() > MAX_CENTRE_DEG {
            return Err(format!(
                "the centre {centre:+.1} deg is more than {MAX_CENTRE_DEG} deg off: is the plate turned?"
            ));
        }
        if centre - left < MIN_SIDE_DEG {
            return Err(format!(
                "full left was only {:.1} deg: turn the bars all the way left",
                centre - left
            ));
        }
        if right - centre < MIN_SIDE_DEG {
            return Err(format!(
                "full right was only {:.1} deg: turn the bars all the way right",
                right - centre
            ));
        }
        Ok(Self {
            centre_deg: centre,
            left_deg: left,
            right_deg: right,
        })
    }

    /// "−0.7/−32.8/+34.2" (one decimal).
    fn text(&self) -> String {
        format!(
            "{:.1}/{:.1}/{:.1}",
            self.centre_deg, self.left_deg, self.right_deg
        )
    }

    fn parse(t: &str) -> Option<Self> {
        let mut it = t.split('/').map(|v| v.trim().parse::<f64>().ok());
        let (c, l, r) = (it.next()??, it.next()??, it.next()??);
        Self::validate(c, l, r).ok()
    }
}

/// The calibrations per plate (by serial number), as stored in the
/// setting [`SETTING_CALIBRATIONS`]: `SERIAL=centre/left/right;…`. Entries
/// that do not parse are dropped.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Calibrations(BTreeMap<String, Calibration>);

impl Calibrations {
    pub fn parse(text: &str) -> Self {
        Self(
            text.split(';')
                .filter_map(|e| {
                    let (k, v) = e.split_once('=')?;
                    let k = k.trim();
                    (!k.is_empty()).then(|| Some((k.to_owned(), Calibration::parse(v)?)))?
                })
                .collect(),
        )
    }

    /// The setting's text; "none" when empty (a text setting is never
    /// empty).
    pub fn to_text(&self) -> String {
        if self.0.is_empty() {
            return "none".into();
        }
        self.0
            .iter()
            .map(|(k, c)| format!("{k}={}", c.text()))
            .collect::<Vec<_>>()
            .join(";")
    }

    pub fn get(&self, serial: &str) -> Option<Calibration> {
        self.0.get(serial).copied()
    }

    pub fn insert(&mut self, serial: &str, c: Calibration) {
        // Serial numbers with the separators would break the text.
        let key: String = serial
            .chars()
            .filter(|ch| !matches!(ch, ';' | '=' | '"' | '\n'))
            .collect();
        self.0.insert(key, c);
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The dead zone with a soft edge: 0 inside, then rising from 0 with a
/// quadratic over the next `dz` degrees and linearly (slope 1) beyond –
/// continuous with a continuous slope.
pub fn dead_zone(x: f64, dz: f64) -> f64 {
    let a = x.abs();
    if dz <= 0.0 {
        return x;
    }
    let out = if a <= dz {
        0.0
    } else if a < 2.0 * dz {
        (a - dz).powi(2) / (2.0 * dz)
    } else {
        a - 1.5 * dz
    };
    out.copysign(x)
}

/// The lean (rad, positive = right) for the front-wheel angle `delta_deg`
/// at `speed` (m/s): κ = tan δ / L, φ = atan(v² κ / g), the sideways
/// acceleration v² κ capped at [`MAX_LATERAL_G`].
pub fn lean_for(delta_deg: f64, speed: f64) -> f64 {
    let kappa = delta_deg.to_radians().tan() / WHEELBASE_M;
    let lateral_g = (speed * speed * kappa / G).clamp(-MAX_LATERAL_G, MAX_LATERAL_G);
    lateral_g.atan()
}

/// The curve a lean rides at `speed` (the server's rule, 5.2.1): for
/// tests and the status line.
pub fn curvature_of_lean(lean: f64, speed: f64) -> f64 {
    if speed <= 0.1 {
        return 0.0;
    }
    G * lean.tan() / (speed * speed)
}

/// Recent raw samples (device time s, degrees) for stillness and medians.
#[derive(Debug, Clone, Default)]
struct Window {
    samples: VecDeque<(f64, f64)>,
}

impl Window {
    fn push(&mut self, t: f64, deg: f64, span: f64) {
        self.samples.push_back((t, deg));
        while self.samples.front().is_some_and(|(t0, _)| t - t0 > span) {
            self.samples.pop_front();
        }
    }

    fn clear(&mut self) {
        self.samples.clear();
    }

    /// Covers at least `span` s (within one sample's tolerance).
    fn covers(&self, span: f64) -> bool {
        match (self.samples.front(), self.samples.back()) {
            (Some(a), Some(b)) => b.0 - a.0 >= span * 0.95,
            _ => false,
        }
    }

    /// Covers `span` and every sample is within [`STILL_DEG`] of their
    /// median (the plate's jitter at rest is ±0.2 – 0.3°).
    fn still(&self, span: f64) -> bool {
        self.covers(span)
            && self
                .median()
                .is_some_and(|m| self.samples.iter().all(|(_, d)| (d - m).abs() < STILL_DEG))
    }

    fn median(&self) -> Option<f64> {
        median(self.samples.iter().map(|s| s.1).collect())
    }

    fn mean(&self) -> Option<f64> {
        let n = self.samples.len();
        (n > 0).then(|| self.samples.iter().map(|s| s.1).sum::<f64>() / n as f64)
    }
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    Some(if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    })
}

/// A step of the guided calibration (Devices → Steering → Calibrate).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalStep {
    Straight,
    Left,
    Right,
}

impl CalStep {
    pub fn prompt(self) -> &'static str {
        match self {
            Self::Straight => "Hold the bars straight and still",
            Self::Left => "Turn the bars fully left and hold them there",
            Self::Right => "Turn the bars fully right and hold them there",
        }
    }
}

/// The guided calibration (spec 3.4.3 (a)): straight, full left, full
/// right, 2 s each; each step starts once the bars are still (and for the
/// sides turned at least [`MIN_SIDE_DEG`] that way) and starts again if
/// they move; the result is the median of each step's samples.
#[derive(Debug, Clone)]
pub struct Wizard {
    step: CalStep,
    still: Window,
    /// The step's samples since it started holding (device time of the
    /// first, the values).
    hold: Option<(f64, Vec<f64>)>,
    centre: Option<f64>,
    left: Option<f64>,
    /// The device time of the last sample.
    now: f64,
}

/// Where the calibration is.
#[derive(Debug, Clone, PartialEq)]
pub enum WizardState {
    /// Waiting for the bars (still, turned the right way).
    Waiting(CalStep),
    /// Holding: this many seconds left of the step.
    Holding(CalStep, f64),
    Done(Calibration),
    Failed(String),
}

impl WizardState {
    /// For the menu and the console.
    pub fn text(&self) -> String {
        match self {
            Self::Waiting(s) => format!("{} ...", s.prompt()),
            Self::Holding(s, left) => format!("{} ({left:.1} s)", s.prompt()),
            Self::Done(c) => format!(
                "Calibrated: centre {:+.1} deg, left {:.1} deg, right {:+.1} deg",
                c.centre_deg, c.left_deg, c.right_deg
            ),
            Self::Failed(why) => format!("Calibration failed: {why}"),
        }
    }
}

impl Default for Wizard {
    fn default() -> Self {
        Self::new()
    }
}

impl Wizard {
    pub fn new() -> Self {
        Self {
            step: CalStep::Straight,
            still: Window::default(),
            hold: None,
            centre: None,
            left: None,
            now: 0.0,
        }
    }

    pub fn step(&self) -> CalStep {
        self.step
    }

    /// Whether the bars are where this step wants them.
    fn placed(&self, deg: f64) -> bool {
        let c = self.centre.unwrap_or(0.0);
        match self.step {
            CalStep::Straight => true,
            CalStep::Left => deg <= c - MIN_SIDE_DEG,
            CalStep::Right => deg >= c + MIN_SIDE_DEG,
        }
    }

    /// One raw sample (device time s, degrees); `Some` once the
    /// calibration ended (done or failed).
    pub fn feed(&mut self, t: f64, deg: f64) -> Option<WizardState> {
        self.now = t;
        self.still.push(t, deg, STILL_SPAN_S);
        let placed = self.placed(deg);
        match &mut self.hold {
            Some((start, values)) => {
                let moved = median(values.clone()).is_some_and(|m| (m - deg).abs() >= STILL_DEG);
                if moved || !placed {
                    self.hold = None;
                    return None;
                }
                values.push(deg);
                if t - *start >= STEP_HOLD_S {
                    let m = median(std::mem::take(values)).expect("samples");
                    self.hold = None;
                    self.still.clear();
                    match self.step {
                        CalStep::Straight => {
                            self.centre = Some(m);
                            self.step = CalStep::Left;
                        }
                        CalStep::Left => {
                            self.left = Some(m);
                            self.step = CalStep::Right;
                        }
                        CalStep::Right => {
                            let c = self.centre.unwrap_or(0.0);
                            let l = self.left.unwrap_or(c);
                            return Some(match Calibration::validate(c, l, m) {
                                Ok(cal) => WizardState::Done(cal),
                                Err(e) => WizardState::Failed(e),
                            });
                        }
                    }
                }
            }
            None => {
                if placed && self.still.still(STILL_SPAN_S) {
                    self.hold = Some((t, vec![deg]));
                }
            }
        }
        // The straight step must already be within the centre rule.
        if self.step == CalStep::Left
            && let Some(c) = self.centre
            && c.abs() > MAX_CENTRE_DEG
        {
            return Some(WizardState::Failed(
                Calibration::validate(c, c - 90.0, c + 90.0).unwrap_err(),
            ));
        }
        None
    }

    pub fn state(&self) -> WizardState {
        match &self.hold {
            Some((start, _)) => {
                WizardState::Holding(self.step, (STEP_HOLD_S - (self.now - start)).max(0.0))
            }
            None => WizardState::Waiting(self.step),
        }
    }
}

/// The plate's link as the ride sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteerLink {
    /// No plate (no angle yet since the start or the last forget).
    Off,
    /// Angles arrive.
    Live,
    /// None for [`STALE_S`]: the last angle is held.
    Holding,
    /// None for [`STALE_S`] + [`HOLD_S`]: straight, "Steering lost".
    Lost,
}

impl SteerLink {
    pub fn text(self) -> &'static str {
        match self {
            Self::Off => "no steering plate",
            Self::Live => "steering",
            Self::Holding => "steering: no readings, holding the last angle",
            Self::Lost => "Steering lost",
        }
    }
}

/// What the plate says for the ride now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SteerOutput {
    pub link: SteerLink,
    /// The front-wheel angle δ (degrees, positive = right) after
    /// calibration, dead zone, sensitivity and invert; 0 while lost or
    /// calibrating.
    pub delta_deg: f64,
}

/// A steering plate's state for the ride (spec 3.4.3).
#[derive(Debug, Clone)]
pub struct Steerer {
    settings: SteerSettings,
    calibrations: Calibrations,
    /// The calibrations changed (a calibration finished): the app saves
    /// [`Self::calibrations_text`] ([`Self::take_calibrations_changed`]).
    calibrations_changed: bool,
    info: SteererInfo,
    /// The centre for this ride (auto centre, drift); `None`: the stored
    /// one (or 0 uncalibrated).
    ride_centre: Option<f64>,
    auto_centred: bool,
    auto: Window,
    drift: Window,
    smoothed: Option<f64>,
    last_raw: Option<f64>,
    /// Device time of the last sample (s).
    last_t: Option<f64>,
    /// App time the last sample was seen at (s), and whether one arrived
    /// since the last [`Self::tick`].
    seen_at: Option<f64>,
    fresh: bool,
    wizard: Option<Wizard>,
    /// The last calibration's result (for the menu's status).
    last_calibration: Option<WizardState>,
    /// Readings since the last [`Self::take_sample_stats`] and the longest
    /// time between two (device time s): the steering log's rate and gaps.
    stat_n: u32,
    stat_max_dt: f64,
}

impl Default for Steerer {
    fn default() -> Self {
        Self::new()
    }
}

impl Steerer {
    pub fn new() -> Self {
        Self {
            settings: SteerSettings::default(),
            calibrations: Calibrations::default(),
            calibrations_changed: false,
            info: SteererInfo::default(),
            ride_centre: None,
            auto_centred: false,
            auto: Window::default(),
            drift: Window::default(),
            smoothed: None,
            last_raw: None,
            last_t: None,
            seen_at: None,
            fresh: false,
            wizard: None,
            last_calibration: None,
            stat_n: 0,
            stat_max_dt: 0.0,
        }
    }

    pub fn settings(&self) -> SteerSettings {
        self.settings
    }

    pub fn set_settings(&mut self, s: SteerSettings) {
        self.settings = s.clamped();
    }

    /// Loads the stored calibrations (the setting's text).
    pub fn set_calibrations_text(&mut self, text: &str) {
        let c = Calibrations::parse(text);
        if c != self.calibrations {
            self.calibrations = c;
        }
    }

    pub fn calibrations_text(&self) -> String {
        self.calibrations.to_text()
    }

    /// Whether a calibration finished since the last call (then save
    /// [`Self::calibrations_text`]).
    pub fn take_calibrations_changed(&mut self) -> bool {
        std::mem::take(&mut self.calibrations_changed)
    }

    pub fn info(&self) -> SteererInfo {
        self.info
    }

    /// The battery is low ([`LOW_BATTERY_PCT`]).
    pub fn battery_low(&self) -> bool {
        self.info.battery_pct.is_some_and(|p| p < LOW_BATTERY_PCT)
    }

    /// The stored calibration of the connected plate.
    pub fn calibration(&self) -> Option<Calibration> {
        self.calibrations.get(self.info.serial?.as_str())
    }

    /// The centre used now (degrees, raw).
    pub fn centre(&self) -> f64 {
        self.ride_centre
            .or(self.calibration().map(|c| c.centre_deg))
            .unwrap_or(0.0)
    }

    /// The last raw angle (degrees).
    pub fn raw(&self) -> Option<f64> {
        self.last_raw
    }

    /// The smoothed raw angle (degrees), before the centre and the rest.
    pub fn smoothed(&self) -> Option<f64> {
        self.smoothed
    }

    /// The readings since the last call and the longest time between two
    /// of them (device time s; the steering debug log's rate and gaps).
    pub fn take_sample_stats(&mut self) -> (u32, f64) {
        (
            std::mem::take(&mut self.stat_n),
            std::mem::take(&mut self.stat_max_dt),
        )
    }

    /// Handles a device event; `true` if it was the plate's.
    pub fn on_event(&mut self, e: &DeviceEvent) -> bool {
        match *e {
            DeviceEvent::Steering {
                angle_deg,
                timestamp,
            } => {
                self.on_sample(angle_deg, timestamp.as_secs_f64());
                true
            }
            DeviceEvent::Steerer(info) => {
                if info.serial != self.info.serial {
                    // Another plate: its own centre.
                    self.ride_centre = None;
                    self.auto_centred = false;
                }
                self.info = info;
                true
            }
            DeviceEvent::Connected { kind } if kind == ocw_devices::ble::sterzo::KIND => {
                // A (re)connect: centre again for this ride's part.
                self.auto_centred = false;
                self.auto.clear();
                self.smoothed = None;
                self.last_t = None;
                true
            }
            _ => false,
        }
    }

    /// One raw angle at device time `t` (s).
    pub fn on_sample(&mut self, raw: f64, t: f64) {
        let dt = self.last_t.map_or(0.0, |l| (t - l).max(0.0));
        self.stat_n = self.stat_n.saturating_add(1);
        self.stat_max_dt = self.stat_max_dt.max(dt);
        self.smoothed = Some(match self.smoothed {
            Some(s) if dt > 0.0 && dt < STALE_S => {
                let a = dt / (SMOOTHING_S + dt);
                s + a * (raw - s)
            }
            _ => raw,
        });
        self.last_raw = Some(raw);
        self.last_t = Some(t);
        self.fresh = true;
        if let Some(w) = &mut self.wizard {
            if let Some(end) = w.feed(t, raw) {
                if let WizardState::Done(c) = end {
                    if let Some(serial) = self.info.serial {
                        self.calibrations.insert(serial.as_str(), c);
                        self.calibrations_changed = true;
                    }
                    self.ride_centre = Some(c.centre_deg);
                }
                self.last_calibration = Some(end);
                self.wizard = None;
            }
            return;
        }
        let stored = self.calibration().map_or(0.0, |c| c.centre_deg);
        // Auto centre after a connect.
        if !self.auto_centred {
            self.auto.push(t, raw, AUTO_CENTRE_STILL_S);
            if self.auto.still(AUTO_CENTRE_STILL_S)
                && let Some(m) = self.auto.median()
            {
                if (m - stored).abs() <= AUTO_CENTRE_MAX_DEG {
                    self.ride_centre = Some(m);
                    self.auto_centred = true;
                    self.drift.clear();
                }
                self.auto.clear();
            }
        }
        // Slow drift: near the centre for a while moves it a little.
        let centre = self.centre();
        if (raw - centre).abs() <= DRIFT_BAND_DEG {
            self.drift.push(t, raw, DRIFT_S + 1.0);
            if self.drift.covers(DRIFT_S)
                && let Some(mean) = self.drift.mean()
            {
                self.ride_centre = Some(centre + DRIFT_SHARE * (mean - centre));
                self.drift.clear();
            }
        } else {
            self.drift.clear();
        }
    }

    /// The front-wheel angle for a raw angle (degrees), without smoothing.
    pub fn correct(&self, raw: f64) -> f64 {
        let centre = self.centre();
        let x = raw - centre;
        let scaled = match self.calibration() {
            Some(c) if x > 0.0 => x * FULL_LOCK_DEG / (c.right_deg - c.centre_deg),
            Some(c) => x * FULL_LOCK_DEG / (c.centre_deg - c.left_deg),
            None => x,
        };
        let d =
            dead_zone(scaled, self.settings.dead_zone_deg) * self.settings.sensitivity_pct / 100.0;
        if self.settings.invert { -d } else { d }
    }

    /// Notes the app time (s) once per frame: the freshness of the angle.
    pub fn tick(&mut self, now_s: f64) {
        if std::mem::take(&mut self.fresh) {
            self.seen_at = Some(now_s);
        }
    }

    pub fn link(&self, now_s: f64) -> SteerLink {
        match self.seen_at {
            None => SteerLink::Off,
            Some(at) if now_s - at < STALE_S => SteerLink::Live,
            Some(at) if now_s - at < STALE_S + HOLD_S => SteerLink::Holding,
            Some(_) => SteerLink::Lost,
        }
    }

    /// The angle for the ride at app time `now_s` (after [`Self::tick`]).
    pub fn output(&self, now_s: f64) -> SteerOutput {
        let link = self.link(now_s);
        let delta_deg = match (link, self.smoothed) {
            _ if self.wizard.is_some() => 0.0,
            (SteerLink::Live | SteerLink::Holding, Some(s)) => self.correct(s),
            _ => 0.0,
        };
        SteerOutput { link, delta_deg }
    }

    /// Forgets the plate (it was disconnected and forgotten).
    pub fn forget(&mut self) {
        let keep = (self.settings, self.calibrations.clone());
        *self = Self::new();
        (self.settings, self.calibrations) = keep;
    }

    /// Starts the guided calibration (Devices → Steering → Calibrate,
    /// `steer.calibrate`); the ride steers straight while it runs.
    pub fn start_calibration(&mut self) -> Result<(), String> {
        if self.seen_at.is_none() {
            return Err("no steering plate connected".into());
        }
        self.wizard = Some(Wizard::new());
        self.last_calibration = None;
        Ok(())
    }

    pub fn cancel_calibration(&mut self) -> bool {
        self.wizard.take().is_some()
    }

    pub fn calibrating(&self) -> bool {
        self.wizard.is_some()
    }

    /// The calibration's state: running, or the last one's result.
    pub fn calibration_state(&self) -> Option<WizardState> {
        self.wizard
            .as_ref()
            .map(Wizard::state)
            .or_else(|| self.last_calibration.clone())
    }

    /// Takes the bars' current position as the centre for this ride
    /// (`steer.centre`).
    pub fn centre_now(&mut self) -> Option<f64> {
        let s = self.smoothed?;
        self.ride_centre = Some(s);
        self.auto_centred = true;
        self.drift.clear();
        Some(s)
    }

    /// One line for `steer.status` and the device page.
    pub fn status(&self, now_s: f64) -> String {
        let out = self.output(now_s);
        let mut s = out.link.text().to_owned();
        if let Some(raw) = self.last_raw {
            s.push_str(&format!(
                ", bars {raw:+.1} deg, wheel {:+.1} deg, centre {:+.1} deg",
                out.delta_deg,
                self.centre()
            ));
        }
        s.push_str(match self.calibration() {
            Some(_) => ", calibrated",
            None => ", not calibrated",
        });
        if let Some(p) = self.info.battery_pct {
            s.push_str(&format!(", battery {p} %"));
            if self.battery_low() {
                s.push_str(" (low: change the batteries)");
            }
        }
        if let Some(c) = self.calibration_state() {
            s.push_str("; ");
            s.push_str(&c.text());
        }
        s
    }
}

/// A side for the junction choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    /// `ClientCore::choose_direction`'s word.
    pub fn word(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// Junction exits by steering (spec 2.2.1 with a plate): a steer of at
/// least [`EXIT_STEER_DEG`] held for [`EXIT_HOLD_S`] chooses that side,
/// once; the bars back within [`EXIT_REARM_DEG`] arm it again (so a key's
/// choice stays until the rider steers again).
#[derive(Debug, Clone, Copy, Default)]
pub struct ExitGesture {
    since: Option<(Side, f64)>,
    fired: bool,
}

impl ExitGesture {
    /// The front-wheel angle at app time `now_s`; a side when a choice is
    /// made.
    pub fn feed(&mut self, delta_deg: f64, now_s: f64) -> Option<Side> {
        if delta_deg.abs() <= EXIT_REARM_DEG {
            self.fired = false;
        }
        let side = if delta_deg >= EXIT_STEER_DEG {
            Some(Side::Right)
        } else if delta_deg <= -EXIT_STEER_DEG {
            Some(Side::Left)
        } else {
            None
        };
        match (side, self.since) {
            (None, _) => {
                self.since = None;
                None
            }
            (Some(s), Some((was, at))) if s == was => {
                if !self.fired && now_s - at >= EXIT_HOLD_S {
                    self.fired = true;
                    return Some(s);
                }
                None
            }
            (Some(s), _) => {
                // A new side (also straight across): a new gesture.
                self.since = Some((s, now_s));
                self.fired = false;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests;
