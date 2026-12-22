//! The navi's screens (spec 3.2 *The status line and the navi screens*,
//! stage H2 of the HUD and navi rework, decided in chat 2026-12-21): the
//! navi in the lower right corner is a bike computer with five screens –
//!
//! 1. **Map** – the navigation map ([`crate::navi_map`]);
//! 2. **Ride** – speed, power, cadence, heart rate, gradient, ride time;
//! 3. **Climb** – the profile ahead coloured by gradient, the gradient
//!    now, the height and the distance to the top of this climb;
//! 4. **Totals** – distance, climbed, average speed, average power,
//!    energy, the place's clock;
//! 5. **Status** – the rider's and the bike's condition with the parts
//!    and their effects (only while damage is on: the damage widget of
//!    [`crate::damage_hud`] lives here), the weather in detail and the
//!    trainer's line as the *Device* field.
//!
//! Each field screen is a grid of fields as on a bike computer: a big
//! value, a small label with the game's own drawn icon
//! ([`crate::hud_icons`]) and the unit.
//!
//! **N** (and its pad button, a tap on the navi) cycles 1 → 2 → … → 5 →
//! hidden → 1 ([`NaviScreens::press`]); hidden, the elevation profile
//! stays where it is. **Automatic switching** while the navi shows
//! (setting `display.navi_auto`: off / crashes / climbs / both):
//! after a crash or a hit (damage on) the Status screen for
//! [`CRASH_S`]; at the start of a climb of at least [`CLIMB_MIN_M`] and
//! [`CLIMB_MIN_GRADE`] on average (from the road's heights ahead,
//! [`climb_ahead`]) the Climb screen until the top. N or a tap during an
//! automatic switch ends it and goes on to the screen after the one shown.
//!
//! The model ([`NaviScreens`], [`climb_ahead`], [`RideTotals`],
//! [`fields`]) is pure; the Bevy part fills a fixed set of nodes inside
//! the navi's bezel (spawned by `navi_map`).

use bevy::prelude::*;
use ocw_core::mps_to_kmh;
use ocw_world::Track;
use ocw_world::gradient::GradeBand;

use crate::RideView;
use crate::hud::{LookAhead, Units};
use crate::hud_icons::{HudIcons, Icon};

// ---------------------------------------------------------------------
// The screens and their cycle (pure)
// ---------------------------------------------------------------------

/// One of the navi's screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NaviScreen {
    Map,
    Ride,
    Climb,
    Totals,
    Status,
}

impl NaviScreen {
    /// The default screens in their order (spec 3.2; H3 makes them
    /// configurable).
    pub const DEFAULT: [NaviScreen; 5] = [
        NaviScreen::Map,
        NaviScreen::Ride,
        NaviScreen::Climb,
        NaviScreen::Totals,
        NaviScreen::Status,
    ];

    /// The screen's title on the navi.
    pub fn title(self) -> &'static str {
        match self {
            NaviScreen::Map => "Map",
            NaviScreen::Ride => "Ride",
            NaviScreen::Climb => "Climb",
            NaviScreen::Totals => "Totals",
            NaviScreen::Status => "Status",
        }
    }

    /// The console's word ("map", "ride", …).
    pub fn word(self) -> &'static str {
        match self {
            NaviScreen::Map => "map",
            NaviScreen::Ride => "ride",
            NaviScreen::Climb => "climb",
            NaviScreen::Totals => "totals",
            NaviScreen::Status => "status",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        Self::DEFAULT
            .into_iter()
            .enumerate()
            .find(|(i, n)| n.word() == s || (i + 1).to_string() == s)
            .map(|(_, n)| n)
    }
}

/// When the navi switches by itself (setting `display.navi_auto`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AutoSwitch {
    Off,
    /// Status after a crash or a hit.
    Crashes,
    /// Climb at the start of a climb.
    Climbs,
    /// Both (the default).
    #[default]
    Both,
}

impl AutoSwitch {
    pub const ALL: [AutoSwitch; 4] = [
        AutoSwitch::Off,
        AutoSwitch::Crashes,
        AutoSwitch::Climbs,
        AutoSwitch::Both,
    ];

    /// The setting's word.
    pub fn word(self) -> &'static str {
        match self {
            AutoSwitch::Off => "off",
            AutoSwitch::Crashes => "crashes",
            AutoSwitch::Climbs => "climbs",
            AutoSwitch::Both => "both",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.word() == s.trim())
    }

    pub fn crashes(self) -> bool {
        matches!(self, AutoSwitch::Crashes | AutoSwitch::Both)
    }

    pub fn climbs(self) -> bool {
        matches!(self, AutoSwitch::Climbs | AutoSwitch::Both)
    }
}

/// How long the Status screen shows after a crash or a hit (s).
pub const CRASH_S: f64 = 5.0;
/// A climb switches to the Climb screen from this length (m) …
pub const CLIMB_MIN_M: f64 = 500.0;
/// … and this average gradient (rise over run).
pub const CLIMB_MIN_GRADE: f64 = 0.03;

/// The navi's screens: the one chosen with N, and the automatic switches
/// shown over it (spec 3.2 *The navi's screens*). Whether the navi shows
/// at all is [`crate::navi_map::ShowMap`] (setting `display.map`): the
/// hidden step of the cycle.
#[derive(Resource, Debug, Clone, PartialEq, Default)]
pub struct NaviScreens {
    /// The screen chosen with N (index into [`NaviScreen::DEFAULT`]).
    pub current: usize,
    /// The automatic switch to Status after a crash: until this time (s).
    pub crash_until: Option<f64>,
    /// The climb the rider is on (its top's track distance, m), whether
    /// or not the Climb screen shows for it: each climb switches once, at
    /// its start.
    pub climb_top: Option<f64>,
    /// The automatic switch to Climb shows (until the top, or N).
    pub climb_shown: bool,
    /// Last frame's hit signal and rider position (rising edge, restarts).
    was_hit: bool,
    last_m: f64,
    /// The setting.
    pub auto: AutoSwitch,
}

impl NaviScreens {
    /// The screens in their order.
    pub fn screens(&self) -> &'static [NaviScreen] {
        &NaviScreen::DEFAULT
    }

    /// The screen shown (`visible`: the navi is shown); the automatic
    /// switches over the chosen one.
    pub fn shown(&self, visible: bool) -> Option<NaviScreen> {
        if !visible {
            return None;
        }
        if self.crash_until.is_some() {
            return Some(NaviScreen::Status);
        }
        if self.climb_shown {
            return Some(NaviScreen::Climb);
        }
        Some(self.screens()[self.current.min(self.screens().len() - 1)])
    }

    /// Whether an automatic switch shows now.
    pub fn switched(&self) -> bool {
        self.crash_until.is_some() || self.climb_shown
    }

    /// N (or a tap on the navi): the next screen, after the last one the
    /// navi hides, hidden the first screen again. During an automatic
    /// switch the switch ends and the screen after the one shown comes.
    /// Returns whether the navi shows after the press.
    pub fn press(&mut self, visible: bool) -> bool {
        if !visible {
            self.current = 0;
            self.end_switches();
            return true;
        }
        let shown = self.shown(true).unwrap_or(NaviScreen::Map);
        self.end_switches();
        let at = self.screens().iter().position(|s| *s == shown).unwrap_or(0);
        if at + 1 >= self.screens().len() {
            self.current = 0;
            false
        } else {
            self.current = at + 1;
            true
        }
    }

    /// Shows screen `s` (the console's `hud.navi SCREEN`): the automatic
    /// switches end.
    pub fn choose(&mut self, s: NaviScreen) {
        self.end_switches();
        if let Some(i) = self.screens().iter().position(|x| *x == s) {
            self.current = i;
        }
    }

    fn end_switches(&mut self) {
        self.crash_until = None;
        self.climb_shown = false;
    }

    /// One frame at `now` (s): `visible`, whether the navi shows; `hit`,
    /// a crash or a hit is signalled now (damage on: the rider's crash,
    /// the widget's loss after a hit – rising edges count); `climb`, the
    /// climb ahead of the rider at `rider_m` (m along the track).
    pub fn update(
        &mut self,
        now: f64,
        visible: bool,
        hit: bool,
        climb: Option<Climb>,
        rider_m: f64,
    ) {
        let new_hit = hit && !self.was_hit;
        self.was_hit = hit;
        // A restart or a jump back: the climb is another one.
        if rider_m < self.last_m - 50.0 {
            self.climb_top = None;
        }
        self.last_m = rider_m;
        // The climb the rider is on: from its start to its top (which may
        // move on while the track grows ahead).
        let before = self.climb_top;
        self.climb_top = match (before, climb) {
            (Some(_), Some(c)) if c.length_m > TOP_REACHED_M => Some(c.top_m),
            (Some(_), _) => None,
            (None, c) => c.filter(Climb::starts).map(|c| c.top_m),
        };
        if !visible {
            // A hidden navi stays hidden: no switch starts, none waits.
            self.end_switches();
            return;
        }
        // The crash: Status for CRASH_S (a new hit starts the time again).
        if !self.auto.crashes() {
            self.crash_until = None;
        } else if new_hit {
            self.crash_until = Some(now + CRASH_S);
        }
        if self.crash_until.is_some_and(|t| now >= t) {
            self.crash_until = None;
        }
        if self.climb_top.is_none() || !self.auto.climbs() {
            self.climb_shown = false;
        } else if before.is_none() && self.screens()[self.current] != NaviScreen::Climb {
            self.climb_shown = true;
        }
    }
}

/// The top counts as reached this close to it (m).
pub const TOP_REACHED_M: f64 = 10.0;

// ---------------------------------------------------------------------
// The climb ahead (pure)
// ---------------------------------------------------------------------

/// The climb ahead of the rider: from the rider to the top.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Climb {
    /// Track distances of the rider and the top (m).
    pub from_m: f64,
    pub top_m: f64,
    /// The height to the top (m) and the distance (m).
    pub gain_m: f64,
    pub length_m: f64,
    /// The top's height (m).
    pub top_h: f64,
    /// The average gradient of the next [`CLIMB_FOOT_M`] (rise over run).
    pub foot_grade: f64,
}

impl Climb {
    /// The same climb seen from `rider_m`, a little further on `track`
    /// (between two scans of the road ahead).
    pub fn seen_from(&self, track: &dyn Track, rider_m: f64) -> Self {
        Self {
            from_m: rider_m,
            gain_m: (self.top_h - track.sample(rider_m).position[1]).max(0.0),
            length_m: (self.top_m - rider_m).max(0.0),
            ..*self
        }
    }

    /// The average gradient to the top (rise over run).
    pub fn grade(&self) -> f64 {
        if self.length_m <= 0.0 {
            0.0
        } else {
            self.gain_m / self.length_m
        }
    }

    /// A climb the navi switches to: at least [`CLIMB_MIN_M`] long and
    /// [`CLIMB_MIN_GRADE`] on average.
    pub fn counts(&self) -> bool {
        self.length_m >= CLIMB_MIN_M && self.grade() >= CLIMB_MIN_GRADE
    }

    /// The rider is at the start of such a climb: the road rises here
    /// already, not only after a flat stretch.
    pub fn starts(&self) -> bool {
        self.counts() && self.foot_grade >= CLIMB_FOOT_GRADE
    }
}

/// The start of a climb: the road's next metres (m) rise at least this
/// much on average (rise over run).
pub const CLIMB_FOOT_M: f64 = 100.0;
pub const CLIMB_FOOT_GRADE: f64 = 0.02;

/// Samples of the road's height ahead (m).
pub const CLIMB_STEP_M: f64 = 20.0;
/// The top: the highest point before the road drops this much below it
/// (m) …
pub const CLIMB_DROP_M: f64 = 10.0;
/// … or runs this far without getting higher (m).
pub const CLIMB_FLAT_M: f64 = 600.0;
/// How far ahead a top is looked for (m).
pub const CLIMB_AHEAD_M: f64 = 25_000.0;

/// The climb from `rider_m` on `track`: the road's heights ahead every
/// [`CLIMB_STEP_M`]; the top is the highest point before the road drops
/// [`CLIMB_DROP_M`] below it or stays below it for [`CLIMB_FLAT_M`] (so a
/// short dip or a flat bit inside a climb does not end it). `None`: the
/// road does not climb (no point ahead higher than the rider), or the
/// track is not known ahead.
pub fn climb_ahead(track: &dyn Track, rider_m: f64) -> Option<Climb> {
    let end = match track.extent() {
        Some((_, hi)) => hi.min(rider_m + CLIMB_AHEAD_M),
        None => rider_m + CLIMB_AHEAD_M,
    };
    let h0 = track.sample(rider_m).position[1];
    let (mut best_h, mut best_d) = (h0, rider_m);
    let mut d = rider_m;
    while d < end {
        d = (d + CLIMB_STEP_M).min(end);
        let h = track.sample(d).position[1];
        if h > best_h + 0.05 {
            best_h = h;
            best_d = d;
        } else if h < best_h - CLIMB_DROP_M || d - best_d > CLIMB_FLAT_M {
            break;
        }
    }
    (best_d > rider_m).then(|| Climb {
        from_m: rider_m,
        top_m: best_d,
        gain_m: best_h - h0,
        length_m: best_d - rider_m,
        top_h: best_h,
        foot_grade: ocw_world::gradient::average_grade(track, rider_m, CLIMB_FOOT_M),
    })
}

/// The Climb screen's profile: `n` bars from the rider to the top (or
/// [`PROFILE_FLAT_M`] ahead without a climb), each its height as a share of
/// the range (0.08 – 1) and the gradient band of its stretch.
pub fn climb_bars(
    track: &dyn Track,
    rider_m: f64,
    climb: Option<&Climb>,
    n: usize,
) -> Vec<(f32, GradeBand)> {
    let n = n.max(2);
    let span = climb
        .map(|c| c.length_m)
        .unwrap_or(PROFILE_FLAT_M)
        .max(CLIMB_STEP_M * 2.0);
    let span = match track.extent() {
        Some((_, hi)) => span.min((hi - rider_m).max(1.0)),
        None => span,
    };
    let step = span / n as f64;
    let heights: Vec<f64> = (0..=n)
        .map(|i| track.sample(rider_m + i as f64 * step).position[1])
        .collect();
    let low = heights.iter().copied().fold(f64::MAX, f64::min);
    let high = heights.iter().copied().fold(f64::MIN, f64::max);
    // A flat road stays low (at least 20 m of range).
    let range = (high - low).max(20.0);
    (0..n)
        .map(|i| {
            let h = heights[i].max(heights[i + 1]);
            let share = (0.08 + 0.92 * (h - low) / range) as f32;
            let grade = (heights[i + 1] - heights[i]) / step;
            (share.clamp(0.08, 1.0), GradeBand::of(grade))
        })
        .collect()
}

/// How far the Climb screen's profile looks without a climb ahead (m).
pub const PROFILE_FLAT_M: f64 = 2000.0;

// ---------------------------------------------------------------------
// The ride's totals (pure)
// ---------------------------------------------------------------------

/// The ride's energy and averages, integrated over the ride time (a
/// paused ride does not count; a restart starts them again).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Default)]
pub struct RideTotals {
    /// The work done (J; positive power only) and the way ridden (m), in
    /// the time counted (s).
    pub energy_j: f64,
    pub ridden_m: f64,
    pub counted_s: f64,
    /// The ride time of the last frame (s).
    last_s: Option<f64>,
}

impl RideTotals {
    /// One frame: the ride's time `elapsed_s`, the power (W) and the speed
    /// (m/s) now. A gap of more than 2 s (joined in the middle of a ride)
    /// is not guessed.
    pub fn step(&mut self, elapsed_s: f64, power_w: f64, speed_mps: f64) {
        let last = self.last_s.unwrap_or(elapsed_s);
        if elapsed_s + 0.5 < last {
            *self = Self::default();
        }
        let dt = elapsed_s - self.last_s.unwrap_or(elapsed_s);
        self.last_s = Some(elapsed_s);
        if dt <= 0.0 || dt > 2.0 {
            return;
        }
        self.energy_j += power_w.max(0.0) * dt;
        self.ridden_m += speed_mps.abs() * dt;
        self.counted_s += dt;
    }

    /// The average power (W), once a second is counted.
    pub fn average_power_w(&self) -> Option<f64> {
        (self.counted_s >= 1.0).then(|| self.energy_j / self.counted_s)
    }

    /// The average speed (m/s), once a second is counted.
    pub fn average_speed_mps(&self) -> Option<f64> {
        (self.counted_s >= 1.0).then(|| self.ridden_m / self.counted_s)
    }
}

// ---------------------------------------------------------------------
// The fields (pure)
// ---------------------------------------------------------------------

/// One field of a screen: a big value, a small label with its icon, the
/// unit.
#[derive(Debug, Clone, PartialEq)]
pub struct NaviField {
    pub label: &'static str,
    pub value: String,
    pub unit: String,
    pub icon: Option<Icon>,
    /// The field's icon turned (degrees clockwise; the wind's arrow).
    pub turn_deg: Option<f32>,
}

impl NaviField {
    fn new(label: &'static str, icon: Option<Icon>, value: String, unit: &str) -> Self {
        Self {
            label,
            value,
            unit: unit.to_string(),
            icon,
            turn_deg: None,
        }
    }

    /// "Speed 32.4 km/h" (tests, the page's hook).
    pub fn text(&self) -> String {
        [self.label, self.value.as_str(), self.unit.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// What a field screen shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ScreenView {
    pub fields: Vec<NaviField>,
    /// Fields side by side.
    pub columns: usize,
    /// The Climb screen's profile.
    pub bars: Vec<(f32, GradeBand)>,
    /// The Status screen's device line (`None`: no device line).
    pub device: Option<String>,
    /// The Status screen shows the damage widget (damage on).
    pub damage: bool,
}

impl ScreenView {
    /// The screen as text (tests, the page's hook): the fields, then the
    /// device line.
    pub fn text(&self) -> String {
        let mut parts: Vec<String> = self.fields.iter().map(NaviField::text).collect();
        if let Some(d) = &self.device {
            parts.push(format!("Device {d}"));
        }
        parts.join(" | ")
    }
}

/// Bars of the Climb screen's profile.
pub const BARS: usize = 40;
/// The most fields a screen has.
pub const MAX_FIELDS: usize = 6;

const NONE: &str = "–";

fn format_time(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

/// The fields of field screen `screen` (`None` for the Map) for the
/// local rider of `view`; `track`: what the HUD looks ahead on (the free
/// ride's path with its preview); `climb`: the climb ahead.
pub fn screen_view(
    screen: NaviScreen,
    view: &RideView,
    track: Option<&dyn Track>,
    climb: Option<&Climb>,
    totals: &RideTotals,
    units: Units,
) -> Option<ScreenView> {
    let local = view.local();
    let f = NaviField::new;
    let speed = |mps: f64| {
        let (s, u) = units.speed(mps_to_kmh(mps));
        (format!("{s:.1}"), u)
    };
    let dist = |m: f64| {
        let (d, u) = units.distance(m.max(0.0));
        (format!("{d:.1}"), u)
    };
    let height = |m: f64| {
        let (h, u) = units.height(m);
        (format!("{h:.0}"), u)
    };
    let grade_now = || -> String {
        match (local, track) {
            (Some(l), Some(t)) => {
                let g = t.sample(l.state.distance).grade * 100.0;
                let g = if g.abs() < 0.05 { 0.0 } else { g };
                format!("{g:.1}")
            }
            _ => NONE.into(),
        }
    };
    let mut out = ScreenView {
        columns: 2,
        ..Default::default()
    };
    match screen {
        NaviScreen::Map => return None,
        NaviScreen::Ride => {
            let (s, su) = local.map_or((NONE.into(), ""), |l| speed(l.state.speed.abs()));
            out.fields = vec![
                f("Speed", Some(Icon::Speed), s, su),
                f(
                    "Power",
                    Some(Icon::Power),
                    local.map_or(NONE.into(), |l| format!("{:.0}", l.power_w)),
                    "W",
                ),
                f(
                    "Cadence",
                    Some(Icon::Cadence),
                    local
                        .and_then(|l| l.cadence_rpm)
                        .map_or(NONE.into(), |c| format!("{c:.0}")),
                    "rpm",
                ),
                f(
                    "Heart rate",
                    Some(Icon::Heart),
                    local
                        .and_then(|l| l.heart_rate_bpm)
                        .map_or(NONE.into(), |h| format!("{h:.0}")),
                    "bpm",
                ),
                f("Gradient", Some(Icon::Grade), grade_now(), "%"),
                f(
                    "Ride time",
                    Some(Icon::Time),
                    format_time(view.elapsed_s),
                    "",
                ),
            ];
        }
        NaviScreen::Climb => {
            out.columns = 3;
            // A bump is no climb: dashes.
            let climb = climb.filter(|c| c.gain_m >= 5.0);
            let (h, hu) = climb.map_or((NONE.into(), ""), |c| height(c.gain_m));
            let (d, du) = climb.map_or((NONE.into(), ""), |c| dist(c.length_m));
            out.fields = vec![
                f("Gradient", Some(Icon::Grade), grade_now(), "%"),
                f("To the top", Some(Icon::Climbed), h, hu),
                f("Top in", Some(Icon::ToGo), d, du),
            ];
            if let (Some(l), Some(t)) = (local, track) {
                out.bars = climb_bars(t, l.state.distance, climb, BARS);
            }
        }
        NaviScreen::Totals => {
            let distance = local.map_or(0.0, |l| l.state.distance.max(0.0));
            let (d, du) = dist(distance);
            let (c, cu) = view.climbing_m.map_or((NONE.into(), ""), height);
            let (a, au) = totals
                .average_speed_mps()
                .map_or((NONE.into(), units.speed(0.0).1), speed);
            let clock = view.sky.as_ref().map_or(NONE.into(), |s| {
                format!("{:02}:{:02}", s.sky.local.hour, s.sky.local.minute)
            });
            out.fields = vec![
                f("Distance", Some(Icon::Distance), d, du),
                f("Climbed", Some(Icon::Climbed), c, cu),
                f("Avg speed", Some(Icon::Speed), a, au),
                f(
                    "Avg power",
                    Some(Icon::Power),
                    totals
                        .average_power_w()
                        .map_or(NONE.into(), |p| format!("{p:.0}")),
                    "W",
                ),
                f(
                    "Energy",
                    Some(Icon::Energy),
                    format!("{:.0}", totals.energy_j / 1000.0),
                    "kJ",
                ),
                f("Clock", Some(Icon::Clock), clock, ""),
            ];
        }
        NaviScreen::Status => {
            out.columns = 3;
            out.damage = view.damage.is_some();
            match &view.weather {
                Some(w) => {
                    let night = view
                        .sky
                        .as_ref()
                        .is_some_and(|s| s.sky.sun.elevation_deg < -0.833);
                    let icon = crate::status_line::weather_icon(w.state.condition(), night);
                    let (t, tu) = match units {
                        Units::Metric => (w.state.temperature_c, "°C"),
                        Units::Imperial => (w.state.temperature_c * 1.8 + 32.0, "°F"),
                    };
                    out.fields
                        .push(f("Temp", Some(icon), format!("{t:.0}"), tu));
                    let mut wind = match &w.rider_wind {
                        Some(rw) => {
                            let deg = crate::status_line::wind_arrow_deg(rw);
                            let (s, u) = units.speed(rw.speed() * 3.6);
                            let (v, u) = if deg.is_some() {
                                (format!("{s:.0}"), u)
                            } else {
                                ("calm".into(), "")
                            };
                            let mut field = f("Wind", Some(Icon::Wind), v, u);
                            field.turn_deg = deg;
                            field
                        }
                        None => {
                            let (s, u) = units.speed(f64::from(w.state.wind_mps) * 3.6);
                            f("Wind", Some(Icon::Wind), format!("{s:.0}"), u)
                        }
                    };
                    if wind.turn_deg.is_none() && wind.value == "calm" {
                        wind.icon = None;
                    }
                    out.fields.push(wind);
                    let p = &w.state;
                    let (v, u) = if p.precip == ocw_weather::Precip::None || p.precip_mm_h < 0.05 {
                        ("none".to_string(), "")
                    } else {
                        (format!("{:.1}", p.precip_mm_h), "mm/h")
                    };
                    let precip_icon = match p.precip {
                        ocw_weather::Precip::Snow
                        | ocw_weather::Precip::Sleet
                        | ocw_weather::Precip::Hail => Icon::Snow,
                        _ => Icon::Rain,
                    };
                    let label = match p.precip {
                        ocw_weather::Precip::None => "Rain",
                        ocw_weather::Precip::Drizzle => "Drizzle",
                        ocw_weather::Precip::Rain => "Rain",
                        ocw_weather::Precip::Snow => "Snow",
                        ocw_weather::Precip::Sleet => "Sleet",
                        ocw_weather::Precip::Hail => "Hail",
                    };
                    out.fields
                        .push(f(label, Some(precip_icon), v.to_string(), u));
                }
                None => {
                    out.fields
                        .push(f("Weather", Some(Icon::Sun), NONE.into(), ""));
                }
            }
            let device = view.status.trim();
            out.device = (!device.is_empty()).then(|| device.to_string());
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------
// Bevy: the fields panel in the navi's bezel
// ---------------------------------------------------------------------

/// The field screens' panel (in place of the map screen).
#[derive(Component)]
pub struct FieldsPanel;
/// The screen's title ("Ride  2/5").
#[derive(Component)]
pub struct ScreenTitle;
/// The grid of fields.
#[derive(Component)]
pub struct FieldGrid;
/// One field cell, its parts.
#[derive(Component, Clone, Copy)]
pub struct Cell(pub usize);
#[derive(Component, Clone, Copy)]
pub struct CellIcon(pub usize);
#[derive(Component, Clone, Copy)]
pub struct CellLabel(pub usize);
#[derive(Component, Clone, Copy)]
pub struct CellValue(pub usize);
#[derive(Component, Clone, Copy)]
pub struct CellUnit(pub usize);
/// The Climb screen's profile and its bars.
#[derive(Component)]
pub struct ProfileBars;
#[derive(Component, Clone, Copy)]
pub struct Bar(pub usize);
/// The Status screen's damage block (holds the damage widget) and its
/// device line.
#[derive(Component)]
pub struct DamageBlock;
#[derive(Component)]
pub struct DeviceLine;
#[derive(Component)]
pub struct DeviceText;

/// The panel's colours.
const PANEL_BG: Color = Color::srgb(0.06, 0.07, 0.08);
const LABEL: Color = Color::srgb(0.66, 0.71, 0.74);
const VALUE: Color = Color::WHITE;
const CELL_BG: Color = Color::srgb(0.11, 0.12, 0.14);

/// Font sizes at the navi's full width ([`crate::navi_map::MAP_W`]).
pub const VALUE_FONT: f32 = 30.0;
pub const LABEL_FONT: f32 = 11.5;
pub const UNIT_FONT: f32 = 12.0;
pub const TITLE_FONT: f32 = 12.0;
/// The label's icon (UI px).
pub const CELL_ICON: f32 = 13.0;

fn text(size: f32, c: Color) -> impl Bundle {
    (
        Text::new(""),
        TextFont {
            font_size: size.into(),
            ..default()
        },
        TextColor(c),
        TextLayout::no_wrap(),
    )
}

/// Spawns the fields panel into the navi's bezel `d` (hidden until a
/// field screen shows).
pub fn spawn_panel(d: &mut ChildSpawnerCommands) {
    use crate::navi_map::{MAP_ASPECT, MAP_W};
    d.spawn((
        Node {
            width: px(MAP_W),
            height: px(MAP_W * MAP_ASPECT),
            flex_direction: FlexDirection::Column,
            row_gap: px(4),
            padding: UiRect::all(px(5)),
            border_radius: BorderRadius::all(px(9)),
            overflow: Overflow::clip(),
            display: Display::None,
            ..default()
        },
        BackgroundColor(PANEL_BG),
        FieldsPanel,
        Pickable::IGNORE,
    ))
    .with_children(|p| {
        p.spawn((text(TITLE_FONT, LABEL), ScreenTitle));
        // The Status screen's damage widget first (spec 3.2: the rider's
        // and the bike's condition with the parts and their effects).
        p.spawn((
            Node {
                flex_direction: FlexDirection::Column,
                display: Display::None,
                ..default()
            },
            DamageBlock,
        ))
        .with_children(crate::damage_hud::spawn_widget);
        // The Climb screen's profile.
        p.spawn((
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::FlexEnd,
                column_gap: px(1),
                height: px(96),
                flex_shrink: 0.0,
                display: Display::None,
                ..default()
            },
            ProfileBars,
        ))
        .with_children(|b| {
            for i in 0..BARS {
                b.spawn((
                    Node {
                        flex_grow: 1.0,
                        flex_basis: px(0),
                        height: Val::Percent(10.0),
                        border_radius: BorderRadius::top(px(1.5)),
                        ..default()
                    },
                    BackgroundColor(Color::srgb(0.35, 0.78, 0.38)),
                    Bar(i),
                ));
            }
        });
        p.spawn((
            Node {
                flex_direction: FlexDirection::Row,
                flex_wrap: FlexWrap::Wrap,
                row_gap: px(4),
                column_gap: px(4),
                // The rows share the screen's height, like a bike
                // computer's.
                flex_grow: 1.0,
                ..default()
            },
            FieldGrid,
        ))
        .with_children(|g| {
            for i in 0..MAX_FIELDS {
                g.spawn((
                    Node {
                        flex_direction: FlexDirection::Column,
                        padding: UiRect::axes(px(5), px(3)),
                        border_radius: BorderRadius::all(px(6)),
                        justify_content: JustifyContent::Center,
                        overflow: Overflow::clip(),
                        display: Display::None,
                        ..default()
                    },
                    BackgroundColor(CELL_BG),
                    Cell(i),
                ))
                .with_children(|c| {
                    c.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: px(4),
                        ..default()
                    })
                    .with_children(|r| {
                        r.spawn((
                            Node {
                                width: px(CELL_ICON),
                                height: px(CELL_ICON),
                                flex_shrink: 0.0,
                                ..default()
                            },
                            ImageNode::default().with_color(LABEL),
                            UiTransform::default(),
                            CellIcon(i),
                        ));
                        r.spawn((text(LABEL_FONT, LABEL), CellLabel(i)));
                    });
                    c.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Baseline,
                        column_gap: px(3),
                        ..default()
                    })
                    .with_children(|r| {
                        r.spawn((text(VALUE_FONT, VALUE), CellValue(i)));
                        r.spawn((text(UNIT_FONT, LABEL), CellUnit(i)));
                    });
                });
            }
        });
        p.spawn((
            Node {
                flex_direction: FlexDirection::Column,
                padding: UiRect::axes(px(5), px(3)),
                border_radius: BorderRadius::all(px(6)),
                display: Display::None,
                ..default()
            },
            BackgroundColor(CELL_BG),
            DeviceLine,
        ))
        .with_children(|c| {
            c.spawn((
                Text::new("Device"),
                TextFont {
                    font_size: LABEL_FONT.into(),
                    ..default()
                },
                TextColor(LABEL),
            ));
            c.spawn((
                Text::new(""),
                TextFont {
                    font_size: 11.0.into(),
                    ..default()
                },
                TextColor(VALUE),
                DeviceText,
            ));
        });
    });
}

/// What the navi shows this frame (for the drawing, the damage widget,
/// the tests and the page's hook `window.ocw.hudMap()`).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct NaviShown {
    /// The screen on the navi (`None`: hidden, or no room).
    pub screen: Option<NaviScreen>,
    /// Shown by an automatic switch.
    pub automatic: bool,
    /// The field screen as text ("" on the Map).
    pub text: String,
    /// The climb ahead (scanned every [`SCAN_M`] or [`SCAN_S`]).
    pub climb: Option<Climb>,
}

/// The road ahead is scanned for a climb again after this way (m) or this
/// time (s): up to 25 km of road are no work for every frame.
pub const SCAN_M: f64 = 10.0;
pub const SCAN_S: f64 = 0.5;

/// The frame's navi model: the totals, the climb ahead, the hit signals,
/// the automatic switches, the screen shown (runs before the drawing).
#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
pub fn update_screens(
    time: Res<Time>,
    view: Option<Res<RideView>>,
    ahead: Option<Res<LookAhead>>,
    units: Option<Res<Units>>,
    show: Res<crate::navi_map::ShowMap>,
    info: Res<crate::navi_map::NaviMapInfo>,
    mut screens: ResMut<NaviScreens>,
    mut totals: ResMut<RideTotals>,
    mut shown: ResMut<NaviShown>,
    // The last scan: the rider's place, the time, the climb.
    mut scan: Local<Option<(f64, f64, Option<Climb>)>>,
) {
    let Some(view) = view else { return };
    let units = units.map_or(Units::Metric, |u| *u);
    let local = view.local().filter(|_| view.flight.is_none());
    if let Some(l) = local {
        totals.step(view.elapsed_s, l.power_w, l.state.speed);
    }
    let track: Option<&dyn Track> = local.map(|l| match &ahead {
        Some(a) => a.track(&view, l.id),
        None => view.track(l.id),
    });
    let rider_m = local.map_or(0.0, |l| l.state.distance);
    let now_s = time.elapsed_secs_f64();
    let climb = match (track, &*scan) {
        (None, _) => {
            *scan = None;
            None
        }
        (Some(t), Some((m, s, c))) if (rider_m - m).abs() < SCAN_M && now_s - s < SCAN_S => {
            c.map(|c| c.seen_from(t, rider_m))
        }
        (Some(t), _) => {
            let c = climb_ahead(t, rider_m);
            *scan = Some((rider_m, now_s, c));
            c
        }
    };
    // A crash or a hit (damage on): the rider's crash, the widget's loss.
    let hit = view.damage.as_ref().is_some_and(|d| d.loss.is_some())
        || (view.damage.is_some() && local.is_some_and(|l| l.crash.is_some()));
    let visible = show.0 && info.rect.is_some();
    screens.update(now_s, visible, hit, climb, rider_m);
    let screen = screens.shown(visible);
    let text = screen
        .and_then(|s| screen_view(s, &view, track, climb.as_ref(), &totals, units))
        .map(|s| s.text())
        .unwrap_or_default();
    let now = NaviShown {
        screen,
        automatic: screens.switched() && visible,
        text,
        climb,
    };
    shown.set_if_neq(now);
}

/// Fills the fields panel for the screen shown.
#[allow(clippy::too_many_arguments, clippy::type_complexity)] // a Bevy system: disjoint UI queries
pub fn draw_screens(
    view: Option<Res<RideView>>,
    ahead: Option<Res<LookAhead>>,
    units: Option<Res<Units>>,
    totals: Res<RideTotals>,
    shown: Res<NaviShown>,
    info: Res<crate::navi_map::NaviMapInfo>,
    icons: Option<Res<HudIcons>>,
    room: Option<ResMut<crate::damage_hud::WidgetRoom>>,
    mut nodes: ParamSet<(
        Query<&mut Node, With<FieldsPanel>>,
        Query<&mut Node, With<crate::navi_map::Screen>>,
        Query<&mut Node, With<ProfileBars>>,
        Query<&mut Node, With<DamageBlock>>,
        Query<&mut Node, With<DeviceLine>>,
        Query<(&Cell, &mut Node)>,
        Query<(&Bar, &mut Node, &mut BackgroundColor)>,
        Query<(&CellIcon, &mut ImageNode, &mut Node, &mut UiTransform)>,
    )>,
    mut texts: ParamSet<(
        Query<&mut Text, With<ScreenTitle>>,
        Query<(&CellLabel, &mut Text, &mut TextFont)>,
        Query<(&CellValue, &mut Text, &mut TextFont)>,
        Query<(&CellUnit, &mut Text, &mut TextFont)>,
        Query<&mut Text, With<DeviceText>>,
    )>,
) {
    let Some(view) = view else { return };
    let units = units.map_or(Units::Metric, |u| *u);
    let screen = shown.screen;
    let set_display = |n: &mut Node, on: bool| {
        let d = if on { Display::Flex } else { Display::None };
        if n.display != d {
            n.display = d;
        }
    };
    let fields_on = screen.is_some_and(|s| s != NaviScreen::Map);
    for mut n in &mut nodes.p1() {
        set_display(&mut n, !fields_on);
    }
    let (w, h) = (info.map[0].max(1.0), info.map[1].max(1.0));
    // The Status screen grows to the left where there is room (the
    // damage widget's words and effects).
    let w = if screen == Some(NaviScreen::Status) {
        status_width(w, info.max_w)
    } else {
        w
    };
    // The damage widget's room: the panel's inside.
    if let Some(mut r) = room {
        let inner = (w - 10.0).max(0.0);
        if r.0 != inner {
            r.0 = inner;
        }
    }
    for mut n in &mut nodes.p0() {
        set_display(&mut n, fields_on);
        if fields_on && (n.width != px(w) || n.min_height != px(h)) {
            n.width = px(w);
            n.min_height = px(h);
            n.height = Val::Auto;
            n.max_height = px(info.max_h.max(h));
        }
    }
    let Some(screen) = screen.filter(|s| *s != NaviScreen::Map) else {
        return;
    };
    let local = view.local().filter(|_| view.flight.is_none());
    let track: Option<&dyn Track> = local.map(|l| match &ahead {
        Some(a) => a.track(&view, l.id),
        None => view.track(l.id),
    });
    let Some(sv) = screen_view(screen, &view, track, shown.climb.as_ref(), &totals, units) else {
        return;
    };
    // The sizes follow the navi's width (smaller on a phone).
    let k = (w / crate::navi_map::MAP_W).clamp(0.55, 1.2);
    let (cols, cell_w) = grid(w, sv.columns);
    let value_font = if cols >= 3 {
        VALUE_FONT * 0.72
    } else {
        VALUE_FONT
    } * k;
    let at = NaviScreen::DEFAULT
        .iter()
        .position(|s| *s == screen)
        .unwrap_or(0);
    let auto = if shown.automatic { "  AUTO" } else { "" };
    for mut t in &mut texts.p0() {
        let s = format!(
            "{}  {}/{}{auto}",
            screen.title().to_uppercase(),
            at + 1,
            NaviScreen::DEFAULT.len()
        );
        if t.0 != s {
            t.0 = s;
        }
    }
    for (c, mut n) in &mut nodes.p5() {
        let on = c.0 < sv.fields.len();
        set_display(&mut n, on);
        if n.width != px(cell_w) {
            n.width = px(cell_w);
        }
    }
    for mut n in &mut nodes.p2() {
        set_display(&mut n, !sv.bars.is_empty());
        let bh = px((96.0 * k).round());
        if n.height != bh {
            n.height = bh;
        }
    }
    for mut n in &mut nodes.p3() {
        set_display(&mut n, sv.damage);
    }
    for mut n in &mut nodes.p4() {
        set_display(&mut n, sv.device.is_some());
    }
    for (b, mut n, mut bg) in &mut nodes.p6() {
        let Some((share, band)) = sv.bars.get(b.0) else {
            continue;
        };
        let hgt = Val::Percent(share * 100.0);
        if n.height != hgt {
            n.height = hgt;
        }
        let c = crate::hud::band_color(*band, false);
        if bg.0 != c {
            bg.0 = c;
        }
    }
    let cell_in = cell_w - 10.0;
    for (l, mut t, mut font) in &mut texts.p1() {
        let s = sv.fields.get(l.0).map_or("", |f| f.label);
        if t.0 != s {
            t.0 = s.to_string();
        }
        let size = label_font(s, cell_in);
        if !matches!(font.font_size, FontSize::Px(p) if (p - size).abs() < 0.1) {
            font.font_size = size.into();
        }
    }
    for (v, mut t, mut font) in &mut texts.p2() {
        let s = sv.fields.get(v.0).map_or("", |f| f.value.as_str());
        if t.0 != s {
            t.0 = s.to_string();
        }
        // A long value (the ride time, "calm") shrinks to its cell, the
        // unit beside it.
        let unit = sv.fields.get(v.0).map_or("", |f| f.unit.as_str());
        let size = value_size(s, unit, value_font, unit_size(k, cell_in), cell_in);
        if !matches!(font.font_size, FontSize::Px(p) if (p - size).abs() < 0.1) {
            font.font_size = size.into();
        }
    }
    for (u, mut t, mut font) in &mut texts.p3() {
        let s = sv.fields.get(u.0).map_or("", |f| f.unit.as_str());
        if t.0 != s {
            t.0 = s.to_string();
        }
        let size = unit_size(k, cell_in);
        if !matches!(font.font_size, FontSize::Px(p) if (p - size).abs() < 0.1) {
            font.font_size = size.into();
        }
    }
    for mut t in &mut texts.p4() {
        let s = sv.device.as_deref().unwrap_or("");
        if t.0 != s {
            t.0 = s.to_string();
        }
    }
    for (i, mut img, mut n, mut tf) in &mut nodes.p7() {
        let field = sv.fields.get(i.0);
        let icon = field.and_then(|f| f.icon);
        let handle = icon.and_then(|ic| icons.as_ref().and_then(|h| h.get(ic)).cloned());
        // A narrow cell keeps its label and leaves the icon out.
        let room = field.is_some_and(|f| icon_fits(f.label, cell_in));
        set_display(&mut n, handle.is_some() && room);
        if let Some(h) = handle
            && img.image != h
        {
            img.image = h;
        }
        let turn = field.and_then(|f| f.turn_deg).unwrap_or(0.0);
        let r = Rot2::degrees(turn);
        if tf.rotation != r {
            tf.rotation = r;
        }
    }
}

/// The grid of a screen `w` UI px wide: how many cells side by side
/// (three only where they are wide enough) and a cell's width.
pub fn grid(w: f32, columns: usize) -> (usize, f32) {
    let inner = w - 10.0;
    let cell = |c: usize| ((inner - 4.0 * (c as f32 - 1.0)) / c as f32).floor();
    let c = columns.max(1);
    if c >= 3 && cell(c) < 60.0 {
        (2, cell(2))
    } else {
        (c, cell(c))
    }
}

/// Whether a label's icon fits beside it in a cell with `room` UI px.
pub fn icon_fits(label: &str, room: f32) -> bool {
    CELL_ICON + 4.0 + label.chars().count() as f32 * LABEL_FONT * 0.6 <= room
}

/// The label's font: smaller where the cell is too narrow for it.
pub fn label_font(label: &str, room: f32) -> f32 {
    let chars = label.chars().count().max(1) as f32;
    ((LABEL_FONT.min(room / (chars * 0.6)) * 2.0).floor() / 2.0).max(6.0)
}

/// The unit's font for the navi's scale `k` in a cell with `room` UI px:
/// at least 9 px, 8 px in the narrowest cells (the least navi).
pub fn unit_size(k: f32, room: f32) -> f32 {
    (UNIT_FONT * k).max(if room < 50.0 { 8.0 } else { 9.0 })
}

/// The value's font: `font`, or as large as the value fits beside its unit.
pub fn value_size(value: &str, unit: &str, font: f32, unit_font: f32, room: f32) -> f32 {
    let unit_w = if unit.is_empty() {
        0.0
    } else {
        3.0 + unit.chars().count() as f32 * unit_font * 0.6
    };
    let chars = value.chars().count().max(1) as f32;
    let fit = (room - unit_w) / (chars * 0.6);
    ((font.min(fit) * 2.0).floor() / 2.0).max(8.0)
}

/// The Status screen's preferred width (UI px; the damage widget's words
/// and effects need more than the map's).
pub const STATUS_W: f32 = 340.0;

/// The Status screen's width: [`STATUS_W`] where the column has room
/// (`max_w`), never narrower than the map screen (`map_w`).
pub fn status_width(map_w: f32, max_w: f32) -> f32 {
    STATUS_W.min(max_w).max(map_w)
}

/// The Status screen's height (UI px) `width` wide: the title, the damage
/// widget (damage on; its notes wrapped), the weather's row and the
/// device line of `device_chars` characters – for the fit test.
pub fn status_height(
    width: f32,
    damage: Option<&crate::damage_hud::DamageWidgetView>,
    device_chars: usize,
) -> f32 {
    let inner = width - 10.0;
    let title = TITLE_FONT * 1.2 + 4.0;
    let widget = damage.map_or(0.0, |d| crate::damage_hud::wrapped_height(d, inner) + 4.0);
    let row = 6.0 + LABEL_FONT * 1.2 + VALUE_FONT * 0.72 * 1.2 + 4.0;
    let per_line = ((inner - 10.0) / (11.0 * 0.6)).floor().max(1.0);
    let device_lines = (device_chars as f32 / per_line).ceil().max(1.0);
    let device = 6.0 + LABEL_FONT * 1.2 + device_lines * 11.0 * 1.2;
    10.0 + title + widget + row + device
}

/// Adds the navi screens' resources and systems (the drawing only where
/// the navi's nodes exist).
pub fn add(app: &mut App) {
    app.init_resource::<NaviScreens>()
        .init_resource::<RideTotals>()
        .init_resource::<NaviShown>();
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::status_line::tests::full_view;
    use ocw_world::Route;

    /// A straight road: flat for 1 km, then a climb of `len` m at
    /// `grade`, then flat again.
    pub(crate) fn climb_route(len: f64, grade: f64) -> Route {
        let mut pts = Vec::new();
        let mut d = 0.0;
        while d <= 1000.0 + len + 3000.0 {
            let h = if d < 1000.0 {
                100.0
            } else if d < 1000.0 + len {
                100.0 + (d - 1000.0) * grade
            } else {
                100.0 + len * grade
            };
            pts.push([d, h, 0.0]);
            d += 10.0;
        }
        Route::from_points("climb", "Col de Test", pts, false, 6.0).unwrap()
    }

    /// The drawing systems run together (Bevy checks their queries only
    /// then: two of them once wanted the same nodes and the app stopped
    /// at its start) and fill the panel for each screen.
    #[test]
    fn the_panel_shows_each_screen() {
        use crate::navi_map::{NaviMapInfo, ShowMap};
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        add(&mut app);
        app.init_resource::<ShowMap>()
            .init_resource::<crate::damage_hud::WidgetRoom>()
            .init_resource::<crate::navi_map::MapAvoidRects>()
            .insert_resource(NaviMapInfo {
                rect: Some([0.0, 0.0, 254.0, 326.0]),
                map: [240.0, 264.0],
                max_h: 500.0,
                max_w: 400.0,
                ..default()
            })
            .insert_resource(full_view())
            .add_systems(
                Update,
                (update_screens, draw_screens)
                    .chain()
                    .after(crate::navi_map::MapFitSet),
            );
        crate::navi_map::add_fit(&mut app);
        app.world_mut()
            .commands()
            .spawn(Node::default())
            .with_children(spawn_panel);
        for s in NaviScreen::DEFAULT {
            app.world_mut().resource_mut::<NaviScreens>().choose(s);
            app.update();
            let w = app.world_mut();
            assert_eq!(w.resource::<NaviShown>().screen, Some(s));
            let panel = w
                .query_filtered::<&Node, With<FieldsPanel>>()
                .single(w)
                .unwrap()
                .display;
            if s == NaviScreen::Map {
                assert_eq!(panel, Display::None);
                continue;
            }
            assert_eq!(panel, Display::Flex, "{s:?}");
            let title = w
                .query_filtered::<&Text, With<ScreenTitle>>()
                .single(w)
                .unwrap();
            assert!(title.0.starts_with(&s.title().to_uppercase()), "{title:?}");
            let cells = w
                .query::<(&Cell, &Node)>()
                .iter(w)
                .filter(|(_, n)| n.display == Display::Flex)
                .count();
            assert!(cells >= 3, "{s:?}: {cells} cells");
            let filled = w
                .query::<(&CellValue, &Text)>()
                .iter(w)
                .filter(|(_, t)| !t.0.is_empty())
                .count();
            assert_eq!(filled, cells, "{s:?}: every shown cell has a value");
        }
    }

    /// N cycles 1 → 2 → … → 5 → hidden → 1.
    #[test]
    fn n_cycles_the_screens_then_hides_then_starts_again() {
        let mut s = NaviScreens::default();
        let mut visible = true;
        let mut seen = vec![s.shown(visible)];
        for _ in 0..7 {
            visible = s.press(visible);
            seen.push(s.shown(visible));
        }
        use NaviScreen::*;
        assert_eq!(
            seen,
            [
                Some(Map),
                Some(Ride),
                Some(Climb),
                Some(Totals),
                Some(Status),
                None,
                Some(Map),
                Some(Ride)
            ]
        );
    }

    /// After a crash (damage on): Status for 5 s, then back to the screen
    /// chosen; a hit during it starts the 5 s again; the setting's values.
    #[test]
    fn a_crash_shows_status_for_5_s_then_goes_back() {
        let mut s = NaviScreens::default();
        s.press(true); // Ride
        s.update(10.0, true, true, None, 0.0);
        assert_eq!(s.shown(true), Some(NaviScreen::Status));
        s.update(12.0, true, true, None, 0.0);
        assert_eq!(s.shown(true), Some(NaviScreen::Status), "held, no new hit");
        s.update(14.9, true, false, None, 0.0);
        assert_eq!(s.shown(true), Some(NaviScreen::Status));
        s.update(15.0, true, false, None, 0.0);
        assert_eq!(s.shown(true), Some(NaviScreen::Ride), "back after 5 s");
        // A second hit at 16 s, another at 19 s: until 24 s.
        s.update(16.0, true, true, None, 0.0);
        s.update(17.0, true, false, None, 0.0);
        s.update(19.0, true, true, None, 0.0);
        s.update(23.9, true, false, None, 0.0);
        assert_eq!(s.shown(true), Some(NaviScreen::Status));
        s.update(24.0, true, false, None, 0.0);
        assert_eq!(s.shown(true), Some(NaviScreen::Ride));
        // Off and climbs only: no switch on a crash.
        for a in [AutoSwitch::Off, AutoSwitch::Climbs] {
            let mut s = NaviScreens {
                auto: a,
                ..Default::default()
            };
            s.update(1.0, true, true, None, 0.0);
            assert_eq!(s.shown(true), Some(NaviScreen::Map), "{a:?}");
        }
        let mut s = NaviScreens {
            auto: AutoSwitch::Crashes,
            ..Default::default()
        };
        s.update(1.0, true, true, None, 0.0);
        assert_eq!(s.shown(true), Some(NaviScreen::Status));
    }

    /// The climb's thresholds: 500 m and 3 % on average switch to Climb
    /// at its start, 450 m or 2.5 % do not.
    #[test]
    fn the_climb_detection_thresholds() {
        for (len, grade, counts) in [
            (600.0, 0.05, true),
            (520.0, 0.031, true),
            (450.0, 0.08, false),
            (2000.0, 0.025, false),
        ] {
            let r = climb_route(len, grade);
            // At the foot of the climb.
            let c = climb_ahead(&r, 1000.0).unwrap();
            assert!(
                (c.top_m - (1000.0 + len)).abs() <= CLIMB_STEP_M,
                "{len} {grade}: {c:?}"
            );
            assert!((c.gain_m - len * grade).abs() < 1.0, "{c:?}");
            assert_eq!(c.counts(), counts, "{len} m at {grade}: {c:?}");
            assert_eq!(c.starts(), counts, "{len} m at {grade}: {c:?}");
        }
        // Flat road, or downhill: no climb.
        let r = climb_route(600.0, 0.05);
        assert!(climb_ahead(&r, 1700.0).is_none(), "after the top");
        // Before the foot: seen ahead, not started yet.
        let c = climb_ahead(&r, 800.0).unwrap();
        assert!(!c.starts(), "{c:?}");
        // A dip inside a climb does not end it: a 6 m dip in 1 km at 6 %.
        let pts: Vec<[f64; 3]> = (0..=300)
            .map(|i| {
                let d = i as f64 * 10.0;
                let mut h = d * 0.06;
                if (400.0..500.0).contains(&d) {
                    h = 24.0 - (d - 400.0) * 0.06;
                }
                if d >= 500.0 {
                    h = 18.0 + (d - 500.0) * 0.06;
                }
                if d > 1500.0 {
                    h = 78.0 - (d - 1500.0) * 0.06;
                }
                [d, h, 0.0]
            })
            .collect();
        let r = Route::from_points("dip", "Dip", pts, false, 6.0).unwrap();
        let c = climb_ahead(&r, 0.0).unwrap();
        assert!((c.top_m - 1500.0).abs() <= CLIMB_STEP_M, "{c:?}");
    }

    /// At the start of a climb Climb shows until the top, then the chosen
    /// screen again; N during it ends it and goes on (the same climb does
    /// not switch again); a hidden navi stays hidden; the settings.
    #[test]
    fn a_climb_shows_climb_until_the_top() {
        let r = climb_route(800.0, 0.06);
        let run = |s: &mut NaviScreens, visible: bool, from: f64, to: f64| {
            let mut seen = Vec::new();
            let mut d = from;
            let mut t = 0.0;
            while d <= to {
                s.update(t, visible, false, climb_ahead(&r, d), d);
                let now = s.shown(visible);
                if seen.last() != Some(&(now)) {
                    seen.push(now);
                }
                d += 10.0;
                t += 1.0;
            }
            seen
        };
        use NaviScreen::*;
        let mut s = NaviScreens::default();
        assert_eq!(
            run(&mut s, true, 0.0, 3000.0),
            [Some(Map), Some(Climb), Some(Map)],
            "climb from its start to its top"
        );
        // The switch starts at the foot (1000 m) and ends at the top
        // (1800 m).
        let mut s = NaviScreens::default();
        assert_eq!(run(&mut s, true, 0.0, 900.0), [Some(Map)], "not before");
        assert_eq!(run(&mut s, true, 910.0, 1500.0), [Some(Map), Some(Climb)]);
        assert!(s.climb_top.is_some_and(|t| (t - 1800.0).abs() <= 20.0));
        run(&mut s, true, 1500.0, 1800.0);
        assert_eq!(s.shown(true), Some(Map), "at the top: back");
        // N during the switch: the next screen after Climb, no switch
        // again on the same climb.
        let mut s = NaviScreens::default();
        run(&mut s, true, 0.0, 1100.0);
        assert_eq!(s.shown(true), Some(Climb));
        assert!(s.press(true));
        assert_eq!(s.shown(true), Some(Totals));
        assert_eq!(run(&mut s, true, 1100.0, 3000.0), [Some(Totals)]);
        // Hidden: stays hidden.
        let mut s = NaviScreens::default();
        assert_eq!(run(&mut s, false, 0.0, 1300.0), [None]);
        // Shown again in the middle of the climb: screen 1, the climb's
        // start is past.
        assert!(s.press(false));
        assert_eq!(run(&mut s, true, 1310.0, 3000.0), [Some(Map)]);
        // The next lap's (a restart's) climb switches again.
        assert_eq!(run(&mut s, true, 0.0, 1300.0), [Some(Map), Some(Climb)]);
        // The settings.
        for (a, switches) in [
            (AutoSwitch::Off, false),
            (AutoSwitch::Crashes, false),
            (AutoSwitch::Climbs, true),
            (AutoSwitch::Both, true),
        ] {
            let mut s = NaviScreens {
                auto: a,
                ..Default::default()
            };
            let seen = run(&mut s, true, 0.0, 1300.0);
            assert_eq!(seen.contains(&Some(Climb)), switches, "{a:?}");
        }
        // A rider already on Climb: no switch (nothing to go back from).
        let mut s = NaviScreens::default();
        s.choose(Climb);
        run(&mut s, true, 0.0, 1300.0);
        assert!(!s.switched());
        // A crash on a climb: Status over Climb for 5 s, then Climb.
        let mut s = NaviScreens::default();
        run(&mut s, true, 0.0, 1100.0);
        s.update(200.0, true, true, climb_ahead(&r, 1110.0), 1110.0);
        assert_eq!(s.shown(true), Some(Status));
        s.update(205.0, true, false, climb_ahead(&r, 1150.0), 1150.0);
        assert_eq!(s.shown(true), Some(Climb));
    }

    /// The parsing of the setting's words and the screens' names.
    #[test]
    fn the_words_parse() {
        for a in AutoSwitch::ALL {
            assert_eq!(AutoSwitch::parse(a.word()), Some(a));
        }
        assert_eq!(AutoSwitch::parse("sometimes"), None);
        assert_eq!(NaviScreen::parse("2"), Some(NaviScreen::Ride));
        assert_eq!(NaviScreen::parse("Totals"), Some(NaviScreen::Totals));
        assert_eq!(NaviScreen::parse("6"), None);
    }

    /// The totals: energy and averages over the ride time, a pause does
    /// not count, a ride joined in its middle is not guessed, a restart
    /// starts again.
    #[test]
    fn the_totals_integrate_the_ride_time() {
        let mut t = RideTotals::default();
        for i in 0..=600 {
            t.step(3000.0 + i as f64 * 0.1, 200.0, 8.0);
        }
        assert!((t.energy_j - 12_000.0).abs() < 1.0, "{t:?}");
        assert!((t.average_power_w().unwrap() - 200.0).abs() < 0.1);
        assert!((t.average_speed_mps().unwrap() - 8.0).abs() < 0.01);
        // Paused (the time stands): nothing more.
        t.step(3060.0, 400.0, 8.0);
        assert!((t.energy_j - 12_000.0).abs() < 1.0);
        // Restart.
        t.step(0.0, 100.0, 8.0);
        assert_eq!(t.energy_j, 0.0);
        assert_eq!(t.average_power_w(), None);
        t.step(1.0, 100.0, 8.0);
        assert!((t.energy_j - 100.0).abs() < 1e-6);
    }

    /// Every value, unit and label fits its cell at the navi's width on
    /// the desktop, on small windows and on a phone, also long values.
    #[test]
    fn every_field_fits_its_cell() {
        let mut v = full_view();
        v.riders[0].state.speed = 22.0;
        v.riders[0].power_w = 1245.0;
        v.riders[0].state.distance = 148_300.0;
        v.climbing_m = Some(4049.0);
        v.elapsed_s = 39_725.0;
        let r = climb_route(15_000.0, 0.09);
        let c = climb_ahead(&r, 1000.0);
        let totals = RideTotals {
            energy_j: 12_345_000.0,
            ridden_m: 148_300.0,
            counted_s: 10_000.0,
            last_s: None,
        };
        for w in [120.0f32, 142.0, 156.0, 200.0, 240.0, 340.0] {
            let k = (w / crate::navi_map::MAP_W).clamp(0.55, 1.2);
            for u in [Units::Metric, Units::Imperial] {
                for s in &NaviScreen::DEFAULT[1..] {
                    let sv = screen_view(*s, &v, Some(&r), c.as_ref(), &totals, u).unwrap();
                    let (cols, cell) = grid(w, sv.columns);
                    assert!(cell * cols as f32 + 4.0 * (cols - 1) as f32 <= w - 9.0);
                    for f in &sv.fields {
                        let unit = unit_size(k, cell - 10.0);
                        let size = value_size(&f.value, &f.unit, VALUE_FONT * k, unit, cell - 10.0);
                        let wide = f.value.chars().count() as f32 * size * 0.6
                            + if f.unit.is_empty() {
                                0.0
                            } else {
                                3.0 + f.unit.chars().count() as f32 * unit * 0.6
                            };
                        assert!(wide <= cell - 9.5, "{w} {s:?}: {f:?} {wide} of {cell}");
                        let l = label_font(f.label, cell - 10.0);
                        assert!(f.label.chars().count() as f32 * l * 0.6 <= cell - 9.5);
                        assert!(l >= 7.0, "{w}: {} readable", f.label);
                    }
                }
            }
        }
    }

    /// Each screen's fields from a ride view: route and free ride,
    /// imperial units, damage on and off.
    #[test]
    fn each_screen_has_its_fields() {
        let mut v = full_view();
        v.sky = Some(crate::sky::SkyView {
            sky: ocw_sky::Sky::at(0, &ocw_sky::Zone::utc(), (47.0, 8.0), 0.0),
            hud: String::new(),
        });
        v.status = "Virtual trainer | SIM 50 % | lean steering".into();
        let totals = RideTotals {
            energy_j: 1_060_000.0,
            ridden_m: 4_830.0,
            counted_s: 4325.0,
            last_s: None,
        };
        let track = v.track(ocw_core::RiderId(1));
        let climb = climb_ahead(track, 4830.0);
        let sv = |s, v: &RideView, u| {
            let t = v.track(ocw_core::RiderId(1));
            screen_view(s, v, Some(t), climb.as_ref(), &totals, u).unwrap()
        };
        assert!(
            screen_view(NaviScreen::Map, &v, None, None, &totals, Units::Metric).is_none(),
            "the map has no fields"
        );
        let ride = sv(NaviScreen::Ride, &v, Units::Metric);
        let labels: Vec<_> = ride.fields.iter().map(|f| f.label).collect();
        assert_eq!(
            labels,
            [
                "Speed",
                "Power",
                "Cadence",
                "Heart rate",
                "Gradient",
                "Ride time"
            ]
        );
        assert!(
            ride.text().starts_with(
                "Speed 32.4 km/h | Power 245 W | Cadence 88 rpm | Heart rate 142 bpm | Gradient "
            ),
            "{}",
            ride.text()
        );
        assert!(
            ride.text().ends_with("Ride time 1:12:05"),
            "{}",
            ride.text()
        );
        let totals_s = sv(NaviScreen::Totals, &v, Units::Metric);
        assert_eq!(
            totals_s.text(),
            "Distance 4.8 km | Climbed 812 m | Avg speed 4.0 km/h | Avg power 245 W | Energy 1060 kJ | Clock 00:00"
        );
        let climb_s = sv(NaviScreen::Climb, &v, Units::Metric);
        assert_eq!(climb_s.fields.len(), 3);
        assert_eq!(climb_s.bars.len(), BARS);
        let status = sv(NaviScreen::Status, &v, Units::Metric);
        assert!(status.damage, "damage on: the widget");
        assert_eq!(
            status.device.as_deref(),
            Some("Virtual trainer | SIM 50 % | lean steering")
        );
        let t = status.text();
        assert!(
            t.contains("Temp ") && t.contains("°C") && t.contains("Wind 12 km/h"),
            "{t}"
        );
        // Damage off: no widget.
        let damage = v.damage.take();
        assert!(!sv(NaviScreen::Status, &v, Units::Metric).damage);
        v.damage = damage;
        // Imperial.
        let ride = sv(NaviScreen::Ride, &v, Units::Imperial);
        assert!(ride.text().starts_with("Speed 20.1 mph"), "{}", ride.text());
        let tot = sv(NaviScreen::Totals, &v, Units::Imperial).text();
        assert!(
            tot.starts_with("Distance 3.0 mi | Climbed 2664 ft"),
            "{tot}"
        );
        let st = sv(NaviScreen::Status, &v, Units::Imperial).text();
        assert!(st.contains("°F") && st.contains("mph"), "{st}");
        // A free ride (no route to go, no climbing yet): the fields keep
        // their places with dashes.
        let mut free = v;
        free.free_ride = true;
        free.route_to_go_m = None;
        free.climbing_m = None;
        free.weather = None;
        free.riders[0].heart_rate_bpm = None;
        let ride = sv(NaviScreen::Ride, &free, Units::Metric);
        assert!(ride.text().contains("Heart rate – bpm"), "{}", ride.text());
        let tot = sv(NaviScreen::Totals, &free, Units::Metric);
        assert!(tot.text().contains("Climbed –"), "{}", tot.text());
        let st = sv(NaviScreen::Status, &free, Units::Metric);
        assert!(st.text().starts_with("Weather –"), "{}", st.text());
    }

    /// The Climb screen's numbers on a real climb: the height and the
    /// distance to the top, the bars rising and coloured by gradient.
    #[test]
    fn the_climb_screen_shows_the_top() {
        let r = climb_route(1500.0, 0.07);
        let mut v = RideView::new(r.clone());
        let mut rider = crate::status_line::tests::rider();
        rider.state.distance = 1200.0;
        v.riders.push(rider);
        let c = climb_ahead(&r, 1200.0);
        let sv = screen_view(
            NaviScreen::Climb,
            &v,
            Some(&r),
            c.as_ref(),
            &RideTotals::default(),
            Units::Metric,
        )
        .unwrap();
        assert_eq!(
            sv.text(),
            "Gradient 7.0 % | To the top 91 m | Top in 1.3 km"
        );
        assert!(sv.bars.first().unwrap().0 < sv.bars.last().unwrap().0);
        assert!(sv.bars.iter().all(|(_, b)| *b == GradeBand::Hard));
    }
}
