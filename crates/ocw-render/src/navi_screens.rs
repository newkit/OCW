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
//! Which screens there are, their order and what the field screens (Ride,
//! Totals, up to eight own ones) show is the rider's choice (H3:
//! [`crate::navi_config`], Settings → Display → HUD → Navi screens).
//!
//! The model ([`NaviScreens`], [`climb_ahead`], [`RideTotals`],
//! [`FieldSource`]) is pure; the Bevy part fills a fixed set of nodes inside
//! the navi's bezel (spawned by `navi_map`).

use bevy::prelude::*;
use ocw_core::mps_to_kmh;
use ocw_world::Track;
use ocw_world::gradient::GradeBand;

use crate::RideView;
use crate::hud::{LookAhead, Units};
use crate::hud_icons::{HudIcons, Icon};
use crate::navi_config::{MAX_FIELDS, NaviConfig, NaviValue, OWN_SCREENS};
use crate::navi_unit::{self, CELL, EM, GROUND, LABEL, TopRow, UnitPlace, VALUE};

// ---------------------------------------------------------------------
// The screens and their cycle (pure)
// ---------------------------------------------------------------------

/// One of the navi's screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NaviScreen {
    Map,
    Ride,
    Climb,
    Totals,
    Status,
    /// One of the rider's own screens (1 to [`OWN_SCREENS`], H3).
    Own(u8),
}

impl NaviScreen {
    /// The standard screens in their default order (spec 3.2;
    /// [`NaviConfig`] has the rider's).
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
            NaviScreen::Own(n) => OWN_TITLES[own_index(n)],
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
            NaviScreen::Own(n) => OWN_WORDS[own_index(n)],
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        Self::DEFAULT
            .into_iter()
            .chain((1..=OWN_SCREENS).map(NaviScreen::Own))
            .find(|n| n.word().eq_ignore_ascii_case(s))
    }
}

const OWN_TITLES: [&str; OWN_SCREENS as usize] = [
    "Own 1", "Own 2", "Own 3", "Own 4", "Own 5", "Own 6", "Own 7", "Own 8",
];
const OWN_WORDS: [&str; OWN_SCREENS as usize] = [
    "own1", "own2", "own3", "own4", "own5", "own6", "own7", "own8",
];

fn own_index(n: u8) -> usize {
    usize::from(n.clamp(1, OWN_SCREENS) - 1)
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
    /// The rider's screens, their order and fields (H3).
    config: NaviConfig,
    /// The screen chosen with N (index into [`Self::screens`]).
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
    /// The screens N cycles through, in their order (never empty).
    pub fn screens(&self) -> Vec<NaviScreen> {
        self.config.shown()
    }

    pub fn config(&self) -> &NaviConfig {
        &self.config
    }

    /// Changes the configuration (the settings): the screen shown stays
    /// where it moves to; one switched off gives its place to the next one,
    /// and an automatic switch to it ends.
    pub fn configure<R>(&mut self, change: impl FnOnce(&mut NaviConfig) -> R) -> R {
        let before = self.chosen();
        let out = change(&mut self.config);
        let screens = self.screens();
        self.current = screens
            .iter()
            .position(|s| *s == before)
            .unwrap_or(self.current.min(screens.len() - 1));
        if !self.config.is_shown(NaviScreen::Status) {
            self.crash_until = None;
        }
        if !self.config.is_shown(NaviScreen::Climb) {
            self.climb_shown = false;
        }
        out
    }

    /// The screen chosen with N, whatever a switch shows over it.
    fn chosen(&self) -> NaviScreen {
        let screens = self.screens();
        screens[self.current.min(screens.len() - 1)]
    }

    /// The screen a word names: "ride", "own1", or its number among the
    /// screens on. One that is off is an error.
    pub fn find(&self, word: &str) -> Result<NaviScreen, String> {
        let screens = self.screens();
        if let Ok(n) = word.trim().parse::<usize>() {
            return n
                .checked_sub(1)
                .and_then(|i| screens.get(i).copied())
                .ok_or_else(|| {
                    format!("the navi has the screens 1 to {}, not {n}", screens.len())
                });
        }
        match NaviScreen::parse(word) {
            Some(s) if screens.contains(&s) => Ok(s),
            Some(s) => Err(format!(
                "the navi screen {} is off (Settings, Display, HUD, Navi screens)",
                s.word()
            )),
            None => Err(format!(
                "next, {} or 1-{}, not {word}",
                screens
                    .iter()
                    .map(|s| s.word())
                    .collect::<Vec<_>>()
                    .join(", "),
                screens.len()
            )),
        }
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
        Some(self.chosen())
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
        let shown = self.shown(true);
        self.end_switches();
        let screens = self.screens();
        let at = screens.iter().position(|s| Some(*s) == shown).unwrap_or(0);
        if at + 1 >= screens.len() {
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
        // A screen that is off never shows, also not by itself (H3).
        if !self.auto.crashes() || !self.config.is_shown(NaviScreen::Status) {
            self.crash_until = None;
        } else if new_hit {
            self.crash_until = Some(now + CRASH_S);
        }
        if self.crash_until.is_some_and(|t| now >= t) {
            self.crash_until = None;
        }
        if self.climb_top.is_none()
            || !self.auto.climbs()
            || !self.config.is_shown(NaviScreen::Climb)
        {
            self.climb_shown = false;
        } else if before.is_none() && self.chosen() != NaviScreen::Climb {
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

/// What the totals read each frame.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sample {
    pub power_w: f64,
    pub speed_mps: f64,
    pub cadence_rpm: Option<f64>,
    pub heart_rate_bpm: Option<f64>,
    pub lap: LapMark,
}

/// Where the ride's laps start (H3): each step of a workout, the parts of
/// an event (its start, each lap, the finish – as the FIT file's laps),
/// else each round of a loop route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LapMark {
    pub workout_step: Option<usize>,
    pub event: Option<(u32, u32)>,
    pub round: Option<u32>,
}

impl LapMark {
    pub fn of(view: &RideView) -> Self {
        Self {
            workout_step: view.workout.as_ref().map(|w| w.step),
            event: view.event_lap,
            round: view.route_lap,
        }
    }

    /// Whether going from `self` to `now` starts a lap.
    fn starts(self, now: Self) -> bool {
        let event = matches!((self.event, now.event), (Some(a), Some(b)) if a != b);
        // In an event its own parts count, not the road's rounds.
        let round =
            now.event.is_none() && matches!((self.round, now.round), (Some(a), Some(b)) if b > a);
        self.workout_step != now.workout_step || event || round
    }
}

/// A mean over time.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Mean {
    sum: f64,
    seconds: f64,
}

impl Mean {
    fn add(&mut self, v: f64, dt: f64) {
        self.sum += v * dt;
        self.seconds += dt;
    }

    fn get(&self) -> Option<f64> {
        (self.seconds >= 1.0).then(|| self.sum / self.seconds)
    }
}

/// The normalised power's averages (s).
const NORM_WINDOW_S: f64 = 30.0;

/// The ride's energy and averages, integrated over the ride time (a
/// paused ride does not count; a restart starts them again).
#[derive(Resource, Debug, Clone, PartialEq, Default)]
pub struct RideTotals {
    /// The work done (J; positive power only) and the way ridden (m), in
    /// the time counted (s).
    pub energy_j: f64,
    pub ridden_m: f64,
    pub counted_s: f64,
    /// The highest speed (m/s).
    pub max_speed_mps: f64,
    /// While pedalling; while a sensor sends one.
    cadence: Mean,
    heart: Mean,
    /// The last [`NORM_WINDOW_S`]: (time counted, energy), at most ten a
    /// second – the short averages of the power.
    recent: std::collections::VecDeque<(f64, f64)>,
    /// Normalised power: the fourth powers of the 30 s averages, one a
    /// second.
    norm: (f64, u32),
    /// The laps before this one, and where this one started (time
    /// counted, energy).
    laps_done: u32,
    lap_from: (f64, f64),
    mark: Option<LapMark>,
    /// The ride time of the last frame (s).
    last_s: Option<f64>,
}

impl RideTotals {
    /// One frame at the ride's time `elapsed_s`. A gap of more than 2 s
    /// (joined in the middle of a ride) is not guessed.
    pub fn step(&mut self, elapsed_s: f64, now: Sample) {
        let last = self.last_s.unwrap_or(elapsed_s);
        if elapsed_s + 0.5 < last {
            *self = Self::default();
        }
        if self.mark.is_some_and(|m| m.starts(now.lap)) {
            self.laps_done += 1;
            self.lap_from = (self.counted_s, self.energy_j);
        }
        self.mark = Some(now.lap);
        let dt = elapsed_s - self.last_s.unwrap_or(elapsed_s);
        self.last_s = Some(elapsed_s);
        if dt <= 0.0 || dt > 2.0 {
            return;
        }
        if self.recent.is_empty() {
            self.recent.push_back((self.counted_s, self.energy_j));
        }
        let before = self.counted_s;
        self.energy_j += now.power_w.max(0.0) * dt;
        self.ridden_m += now.speed_mps.abs() * dt;
        self.counted_s += dt;
        self.max_speed_mps = self.max_speed_mps.max(now.speed_mps.abs());
        if let Some(c) = now.cadence_rpm.filter(|c| *c > 0.0) {
            self.cadence.add(c, dt);
        }
        if let Some(h) = now.heart_rate_bpm.filter(|h| *h > 0.0) {
            self.heart.add(h, dt);
        }
        if self
            .recent
            .back()
            .is_none_or(|(t, _)| self.counted_s - t >= 0.1)
        {
            self.recent.push_back((self.counted_s, self.energy_j));
        }
        // One sample older than the window stays (to read between).
        while self
            .recent
            .get(1)
            .is_some_and(|(t, _)| self.counted_s - t >= NORM_WINDOW_S)
        {
            self.recent.pop_front();
        }
        if self.counted_s >= NORM_WINDOW_S
            && self.counted_s.floor() > before.floor()
            && let Some(p) = self.power_over_w(NORM_WINDOW_S)
        {
            self.norm.0 += p.powi(4);
            self.norm.1 += 1;
        }
    }

    /// The average power of the last `window_s` seconds (at most
    /// [`NORM_WINDOW_S`]; at the start of what there is).
    pub fn power_over_w(&self, window_s: f64) -> Option<f64> {
        let from = (self.counted_s - window_s).max(0.0);
        let i = self.recent.iter().rposition(|(t, _)| *t <= from)?;
        let (t0, e0) = self.recent[i];
        let (t1, e1) = self
            .recent
            .get(i + 1)
            .copied()
            .unwrap_or((self.counted_s, self.energy_j));
        let share = if t1 > t0 {
            (from - t0) / (t1 - t0)
        } else {
            0.0
        };
        let span = self.counted_s - from;
        (span > 0.0).then(|| (self.energy_j - (e0 + (e1 - e0) * share)) / span)
    }

    /// The normalised power (W), after the first 30 s.
    pub fn normalised_power_w(&self) -> Option<f64> {
        (self.norm.1 > 0).then(|| (self.norm.0 / f64::from(self.norm.1)).powf(0.25))
    }

    /// The average power (W), once a second is counted.
    pub fn average_power_w(&self) -> Option<f64> {
        (self.counted_s >= 1.0).then(|| self.energy_j / self.counted_s)
    }

    /// The average speed (m/s), once a second is counted.
    pub fn average_speed_mps(&self) -> Option<f64> {
        (self.counted_s >= 1.0).then(|| self.ridden_m / self.counted_s)
    }

    /// The average cadence (rpm) while pedalling, the average heart rate.
    pub fn average_cadence_rpm(&self) -> Option<f64> {
        self.cadence.get()
    }

    pub fn average_heart_rate_bpm(&self) -> Option<f64> {
        self.heart.get()
    }

    /// The lap (1 = the first), its time (s) and its average power (W).
    pub fn lap(&self) -> u32 {
        self.laps_done + 1
    }

    pub fn lap_s(&self) -> f64 {
        self.counted_s - self.lap_from.0
    }

    pub fn lap_power_w(&self) -> Option<f64> {
        let s = self.lap_s();
        (s >= 1.0).then(|| (self.energy_j - self.lap_from.1) / s)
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
/// Riders this close count as nearby (m, as the crow flies).
pub const NEAR_M: f64 = 200.0;

const NONE: &str = "–";

fn format_time(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

fn format_left(seconds: f64) -> String {
    let s = seconds.max(0.0).ceil() as u64;
    if s >= 3600 {
        format_time(s as f64)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The heart rate's zone (1 to 5: below 60, 70, 80, 90 % of the maximum
/// heart rate, and above).
pub fn heart_zone(bpm: f64, max_bpm: u32) -> u8 {
    let share = bpm / f64::from(max_bpm.max(1));
    1 + [0.6, 0.7, 0.8, 0.9].iter().filter(|z| share >= **z).count() as u8
}

/// What the fields are read from: the local rider of `view`; `track`,
/// what the HUD looks ahead on (the free ride's path with its preview);
/// `climb`, the climb ahead.
#[derive(Clone, Copy)]
pub struct FieldSource<'a> {
    pub view: &'a RideView,
    pub track: Option<&'a dyn Track>,
    pub climb: Option<&'a Climb>,
    pub totals: &'a RideTotals,
    pub units: Units,
}

impl FieldSource<'_> {
    fn speed(&self, mps: Option<f64>) -> (String, &'static str) {
        let (s, u) = self.units.speed(mps_to_kmh(mps.unwrap_or(0.0)));
        (mps.map_or(NONE.into(), |_| format!("{s:.1}")), u)
    }

    fn distance(&self, m: Option<f64>) -> (String, &'static str) {
        m.map_or((NONE.into(), ""), |m| {
            let (d, u) = self.units.distance(m.max(0.0));
            (format!("{d:.1}"), u)
        })
    }

    fn height(&self, m: Option<f64>) -> (String, &'static str) {
        m.map_or((NONE.into(), ""), |m| {
            let (h, u) = self.units.height(m);
            (ocw_core::rounded(h, 0), u)
        })
    }

    /// Other riders within [`NEAR_M`] of the own one (not the Echo rider).
    fn riders_near(&self) -> Option<usize> {
        let at = |r: &crate::RiderView| {
            Vec3::from(
                self.view
                    .track(r.id)
                    .sample(r.state.distance)
                    .position
                    .map(|x| x as f32),
            )
        };
        let own = at(self.view.local()?);
        Some(
            self.view
                .riders
                .iter()
                .filter(|r| !r.is_local && Some(r.id) != self.view.echo)
                .filter(|r| f64::from(at(r).distance(own)) <= NEAR_M)
                .count(),
        )
    }

    /// The field of value `v`: what cannot be known now is a dash (no
    /// sensor, no route, no workout), the field keeps its place.
    pub fn field(&self, v: NaviValue, max_heart_rate: u32) -> NaviField {
        use NaviValue as V;
        let (view, totals) = (self.view, self.totals);
        let local = view.local();
        let f = |icon: Icon, value: String, unit: &str| {
            NaviField::new(v.label(), Some(icon), value, unit)
        };
        let whole = |x: Option<f64>| x.map_or(NONE.into(), |x| ocw_core::rounded(x, 0));
        // A bump is no climb: dashes.
        let climb = self.climb.filter(|c| c.gain_m >= 5.0);
        let workout = view.workout.as_ref();
        match v {
            V::Speed => {
                let (s, u) =
                    local.map_or((NONE.into(), ""), |l| self.speed(Some(l.state.speed.abs())));
                f(Icon::Speed, s, u)
            }
            V::SpeedAvg => {
                let (s, u) = self.speed(totals.average_speed_mps());
                f(Icon::Speed, s, u)
            }
            V::SpeedMax => {
                let (s, u) = self.speed((totals.counted_s >= 1.0).then_some(totals.max_speed_mps));
                f(Icon::Speed, s, u)
            }
            V::Distance => {
                let (d, u) = self.distance(Some(local.map_or(0.0, |l| l.state.distance)));
                f(Icon::Distance, d, u)
            }
            V::ToGo => {
                let (d, u) = self.distance(view.route_to_go_m);
                f(Icon::ToGo, d, u)
            }
            V::Power => f(Icon::Power, whole(local.map(|l| l.power_w)), "W"),
            V::Power3s => f(Icon::Power, whole(totals.power_over_w(3.0)), "W"),
            V::Power10s => f(Icon::Power, whole(totals.power_over_w(10.0)), "W"),
            V::PowerAvg => f(Icon::Power, whole(totals.average_power_w()), "W"),
            V::PowerNorm => f(Icon::Power, whole(totals.normalised_power_w()), "W"),
            V::PowerKg => {
                let kg = view.rider_mass_kg.filter(|kg| *kg > 0.0);
                let x = local.zip(kg).map(|(l, kg)| l.power_w / kg);
                f(
                    Icon::Power,
                    x.map_or(NONE.into(), |x| ocw_core::rounded(x, 1)),
                    "W/kg",
                )
            }
            V::Cadence => f(
                Icon::Cadence,
                whole(local.and_then(|l| l.cadence_rpm)),
                "rpm",
            ),
            V::CadenceAvg => f(Icon::Cadence, whole(totals.average_cadence_rpm()), "rpm"),
            V::HeartRate => f(
                Icon::Heart,
                whole(local.and_then(|l| l.heart_rate_bpm)),
                "bpm",
            ),
            V::HeartZone => match local.and_then(|l| l.heart_rate_bpm) {
                Some(h) => f(
                    Icon::Heart,
                    heart_zone(h, max_heart_rate).to_string(),
                    "of 5",
                ),
                None => f(Icon::Heart, NONE.into(), ""),
            },
            V::HeartAvg => f(Icon::Heart, whole(totals.average_heart_rate_bpm()), "bpm"),
            V::Energy => f(Icon::Energy, whole(Some(totals.energy_j / 1000.0)), "kJ"),
            V::Gradient => {
                let g = local
                    .zip(self.track)
                    .map(|(l, t)| t.sample(l.state.distance).grade * 100.0);
                f(
                    Icon::Grade,
                    g.map_or(NONE.into(), |g| ocw_core::rounded(g, 1)),
                    "%",
                )
            }
            V::Climbed => {
                let (h, u) = self.height(view.climbing_m);
                f(Icon::Climbed, h, u)
            }
            V::Altitude => {
                let (h, u) = self.height(view.position.map(|p| p.2));
                f(Icon::Grade, h, u)
            }
            V::ToTop => {
                let (h, u) = self.height(climb.map(|c| c.gain_m));
                f(Icon::Climbed, h, u)
            }
            V::TopIn => {
                let (d, u) = self.distance(climb.map(|c| c.length_m));
                f(Icon::ToGo, d, u)
            }
            V::Lap => f(Icon::Time, totals.lap().to_string(), ""),
            V::LapTime => f(Icon::Time, format_time(totals.lap_s()), ""),
            V::LapPower => f(Icon::Power, whole(totals.lap_power_w()), "W"),
            V::Target => f(Icon::Power, whole(workout.and_then(|w| w.target_w)), "W"),
            V::StepLeft => f(
                Icon::Time,
                workout
                    .and_then(|w| w.step_left_s)
                    .map_or(NONE.into(), format_left),
                "",
            ),
            V::WorkoutLeft => f(
                Icon::Time,
                workout
                    .and_then(|w| w.left_s)
                    .map_or(NONE.into(), format_left),
                "",
            ),
            V::RideTime => f(Icon::Time, format_time(view.elapsed_s), ""),
            V::Clock => f(
                Icon::Clock,
                view.sky
                    .as_ref()
                    .map_or(NONE.into(), |s| s.sky.local.hh_mm()),
                "",
            ),
            V::Temperature => self.temperature(),
            V::Wind => self.wind(),
            V::Rain => self.rain(),
            V::Riders => {
                let mut field = f(
                    Icon::Distance,
                    self.riders_near().map_or(NONE.into(), |n| n.to_string()),
                    "near",
                );
                field.icon = None;
                field
            }
        }
    }

    fn temperature(&self) -> NaviField {
        let label = NaviValue::Temperature.label();
        let Some(w) = &self.view.weather else {
            return NaviField::new(label, Some(Icon::Sun), NONE.into(), "");
        };
        let night = self
            .view
            .sky
            .as_ref()
            .is_some_and(|s| s.sky.sun.elevation_deg < -0.833);
        let icon = crate::status_line::weather_icon(w.state.condition(), night);
        let (t, u) = match self.units {
            Units::Metric => (w.state.temperature_c, "°C"),
            Units::Imperial => (w.state.temperature_c * 1.8 + 32.0, "°F"),
        };
        NaviField::new(label, Some(icon), ocw_core::rounded(t, 0), u)
    }

    /// The wind at the rider with its arrow relative to the heading.
    fn wind(&self) -> NaviField {
        let label = NaviValue::Wind.label();
        let Some(w) = &self.view.weather else {
            return NaviField::new(label, None, NONE.into(), "");
        };
        let Some(rw) = &w.rider_wind else {
            let (s, u) = self.units.speed(f64::from(w.state.wind_mps) * 3.6);
            return NaviField::new(label, Some(Icon::Wind), format!("{s:.0}"), u);
        };
        let Some(deg) = crate::status_line::wind_arrow_deg(rw) else {
            return NaviField::new(label, None, "calm".into(), "");
        };
        let (s, u) = self.units.speed(rw.speed() * 3.6);
        let mut field = NaviField::new(label, Some(Icon::Wind), format!("{s:.0}"), u);
        field.turn_deg = Some(deg);
        field
    }

    /// The rain, snow, sleet or hail falling now, by its name.
    fn rain(&self) -> NaviField {
        use ocw_weather::Precip;
        let Some(w) = &self.view.weather else {
            return NaviField::new(NaviValue::Rain.label(), Some(Icon::Rain), NONE.into(), "");
        };
        let p = &w.state;
        let (v, u) = if p.precip == Precip::None || p.precip_mm_h < 0.05 {
            ("none".to_string(), "")
        } else {
            (format!("{:.1}", p.precip_mm_h), "mm/h")
        };
        let (label, icon) = match p.precip {
            Precip::None | Precip::Rain => ("Rain", Icon::Rain),
            Precip::Drizzle => ("Drizzle", Icon::Rain),
            Precip::Snow => ("Snow", Icon::Snow),
            Precip::Sleet => ("Sleet", Icon::Snow),
            Precip::Hail => ("Hail", Icon::Snow),
        };
        NaviField::new(label, Some(icon), v, u)
    }
}

/// What screen `screen` of `config` shows (`None` for the Map).
pub fn screen_view(
    screen: NaviScreen,
    config: &NaviConfig,
    from: &FieldSource,
) -> Option<ScreenView> {
    let view = from.view;
    let field = |v: &NaviValue| from.field(*v, config.max_heart_rate);
    let mut out = ScreenView::default();
    match screen {
        NaviScreen::Map => return None,
        NaviScreen::Ride | NaviScreen::Totals | NaviScreen::Own(_) => {
            out.fields = config.fields(screen).iter().map(field).collect();
            // One and two fields have the whole width.
            out.columns = if out.fields.len() <= 2 { 1 } else { 2 };
        }
        NaviScreen::Climb => {
            out.columns = 3;
            out.fields = [NaviValue::Gradient, NaviValue::ToTop, NaviValue::TopIn]
                .iter()
                .map(field)
                .collect();
            if !view.wild
                && let (Some(l), Some(t)) = (view.local(), from.track)
            {
                let climb = from.climb.filter(|c| c.gain_m >= 5.0);
                out.bars = climb_bars(t, l.state.distance, climb, BARS);
            }
        }
        NaviScreen::Status => {
            out.columns = 3;
            out.damage = view.damage.is_some();
            out.fields = if view.weather.is_some() {
                vec![from.temperature(), from.wind(), from.rain()]
            } else {
                vec![NaviField::new("Weather", Some(Icon::Sun), NONE.into(), "")]
            };
            let device = view.status.trim();
            out.device = (!device.is_empty()).then(|| device.to_string());
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------
// Bevy: the fields panel in the navi's bezel
// ---------------------------------------------------------------------

/// The row over every screen ([`navi_unit::TopRow`]): the screen's title
/// ("RIDE 2/5"), the place's clock, the lights of the gradient.
#[derive(Component)]
pub struct ScreenTitle;
#[derive(Component)]
pub struct ScreenClock;
#[derive(Component, Clone, Copy)]
pub struct Light(pub usize);
/// The field screens' panel (in place of the map screen).
#[derive(Component)]
pub struct FieldsPanel;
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

/// The values' font of a screen with `fields` fields in `columns` columns
/// (at the navi's full width): the fewer, the bigger.
pub fn value_font(fields: usize, columns: usize) -> f32 {
    match (columns, fields) {
        (3.., _) => VALUE_FONT * 0.72,
        (_, 0 | 1) => 80.0,
        (_, 2) => 54.0,
        (_, 3 | 4) => 38.0,
        (_, 5 | 6) => VALUE_FONT,
        _ => 25.0,
    }
}

/// Font sizes at the navi's full width ([`crate::navi_map::MAP_W`]).
pub const VALUE_FONT: f32 = 30.0;
pub const LABEL_FONT: f32 = 11.5;
pub const UNIT_FONT: f32 = 12.0;
/// The title and the clock.
pub const TITLE_FONT: f32 = 12.5;
/// The top row: the line of text, the lights under it.
pub const TITLE_H: f32 = 15.0;
pub const LIGHT_H: f32 = 4.0;
const LIGHT_GAP: f32 = 2.0;
/// The top row's height (UI px).
pub const TOP_H: f32 = TITLE_H + LIGHT_GAP + LIGHT_H;
/// The least font of a value beside its unit (UI px; [`navi_unit::unit_place`]).
pub const VALUE_WITH_UNIT_MIN: f32 = 12.0;
/// The least font of a name with its unit behind it.
pub const NAME_WITH_UNIT_MIN: f32 = 8.0;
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

/// Spawns the top row into the navi's bezel `d`: on every screen, over the
/// banner, as on the unit in VR.
pub fn spawn_top(d: &mut ChildSpawnerCommands) {
    d.spawn((
        Node {
            height: px(TOP_H),
            flex_shrink: 0.0,
            flex_direction: FlexDirection::Column,
            row_gap: px(LIGHT_GAP),
            ..default()
        },
        Pickable::IGNORE,
    ))
    .with_children(|t| {
        t.spawn(Node {
            height: px(TITLE_H),
            flex_shrink: 0.0,
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(TITLE_PAD)),
            ..default()
        })
        .with_children(|r| {
            r.spawn((text(TITLE_FONT, LABEL), ScreenTitle));
            r.spawn((text(TITLE_FONT, VALUE), ScreenClock));
        });
        t.spawn(Node {
            height: px(LIGHT_H),
            flex_shrink: 0.0,
            column_gap: px(3),
            padding: UiRect::horizontal(px(TITLE_PAD)),
            ..default()
        })
        .with_children(|r| {
            for i in 0..navi_unit::LIGHTS {
                r.spawn((
                    Node {
                        flex_grow: 1.0,
                        flex_basis: px(0),
                        border_radius: BorderRadius::all(px(1.5)),
                        ..default()
                    },
                    BackgroundColor(navi_unit::LIGHT_OFF),
                    Light(i),
                ));
            }
        });
    });
}

/// The top row's inner margin (each side).
const TITLE_PAD: f32 = 2.0;

/// The font of the title and the clock on a screen `width` UI px wide: both
/// with at least two characters between them.
pub fn title_font(top: &TopRow, width: f32) -> f32 {
    // At least "STATUS 5/5  ☼ 14:00", so that the size is the same on every
    // standard screen.
    let chars = (top.title.chars().count() + top.clock.chars().count() + 2).max(19) as f32;
    let fit = (width - 2.0 * TITLE_PAD) / (chars * EM);
    (fit.min(TITLE_FONT) * 2.0).floor() / 2.0
}

/// Fills the top row: only what changed.
#[allow(clippy::type_complexity)] // a Bevy system: disjoint UI queries
pub fn draw_top(
    shown: Res<NaviShown>,
    info: Res<crate::navi_map::NaviMapInfo>,
    mut texts: ParamSet<(
        Query<(&mut Text, &mut TextFont), With<ScreenTitle>>,
        Query<(&mut Text, &mut TextFont), With<ScreenClock>>,
    )>,
    mut lights: Query<(&Light, &mut BackgroundColor)>,
) {
    if info.rect.is_none() || shown.screen.is_none() {
        return;
    }
    let top = &shown.top;
    let size = title_font(top, screen_width(shown.screen, &info));
    let set = |t: &mut Mut<Text>, f: &mut Mut<TextFont>, s: &str| {
        if t.0 != s {
            t.0 = s.to_string();
        }
        if f.font_size != FontSize::Px(size) {
            f.font_size = size.into();
        }
    };
    for (mut t, mut f) in &mut texts.p0() {
        set(&mut t, &mut f, &top.title);
    }
    for (mut t, mut f) in &mut texts.p1() {
        set(&mut t, &mut f, &top.clock);
    }
    for (l, mut bg) in &mut lights {
        let c = top.lights.color(l.0);
        if bg.0 != c {
            bg.0 = c;
        }
    }
}

/// The width of screen `screen` (UI px): the map's, the Status screen's more
/// where there is room (the damage widget's words and effects).
pub fn screen_width(screen: Option<NaviScreen>, info: &crate::navi_map::NaviMapInfo) -> f32 {
    let w = info.map[0].max(1.0);
    if screen == Some(NaviScreen::Status) {
        status_width(w, info.max_w)
    } else {
        w
    }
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
        BackgroundColor(GROUND),
        FieldsPanel,
        Pickable::IGNORE,
    ))
    .with_children(|p| {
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
                    BackgroundColor(CELL),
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
            BackgroundColor(CELL),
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
    /// The row over the screen.
    pub top: TopRow,
    /// The field screen as text ("" on the Map).
    pub text: String,
    /// The climb ahead (scanned every [`SCAN_M`] or [`SCAN_S`]).
    pub climb: Option<Climb>,
    /// The slim bar's values while it stands in for the navi
    /// ([`crate::navi_bar`]).
    pub bar: Vec<NaviField>,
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
    vr: Option<Res<crate::vr::VrSession>>,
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
        totals.step(
            view.elapsed_s,
            Sample {
                power_w: l.power_w,
                speed_mps: l.state.speed,
                cadence_rpm: l.cadence_rpm,
                heart_rate_bpm: l.heart_rate_bpm,
                lap: LapMark::of(&view),
            },
        );
    }
    let track: Option<&dyn Track> = local.map(|l| match &ahead {
        Some(a) => a.track(&view, l.id),
        None => view.track(l.id),
    });
    let rider_m = local.map_or(0.0, |l| l.state.distance);
    let now_s = time.elapsed_secs_f64();
    let climb = match (track.filter(|_| !view.wild), &*scan) {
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
    // In VR the screens are on the bike computer (H4), whether or not the
    // window has room for the navi. The slim bar counts as the navi: N and
    // the switches go on.
    let visible =
        show.0 && (info.rect.is_some() || info.bar.is_some() || vr.is_some_and(|v| v.shown));
    screens.update(now_s, visible, hit, climb, rider_m);
    let screen = screens.shown(visible);
    let from = FieldSource {
        view: &view,
        track,
        climb: climb.as_ref(),
        totals: &totals,
        units,
    };
    let bar = match (screen, info.bar) {
        (Some(s), Some(b)) => crate::navi_bar::bar_fields(s, screens.config(), &from, b.fit.cells),
        _ => Vec::new(),
    };
    let text = screen
        .and_then(|s| screen_view(s, screens.config(), &from))
        .map(|s| s.text())
        .unwrap_or_default();
    let automatic = screens.switched() && visible;
    let now = NaviShown {
        screen,
        automatic,
        top: navi_unit::top_row(&screens, screen, automatic, &from),
        text,
        climb,
        bar,
    };
    shown.set_if_neq(now);
}

/// Fills the fields panel for the screen shown.
#[allow(clippy::too_many_arguments, clippy::type_complexity)] // a Bevy system: disjoint UI queries
pub fn draw_screens(
    view: Option<Res<RideView>>,
    ahead: Option<Res<LookAhead>>,
    units: Option<Res<Units>>,
    (totals, screens): (Res<RideTotals>, Res<NaviScreens>),
    shown: Res<NaviShown>,
    info: Res<crate::navi_map::NaviMapInfo>,
    icons: Option<Res<HudIcons>>,
    (room, brief, heart): (
        Option<ResMut<crate::damage_hud::WidgetRoom>>,
        Option<ResMut<crate::damage_hud::WidgetBrief>>,
        Option<Res<crate::heart_hud::HeartState>>,
    ),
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
        Query<(&CellLabel, &mut Text, &mut TextFont)>,
        Query<(&CellValue, &mut Text, &mut TextFont, &mut TextColor)>,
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
    let (w, h) = (screen_width(screen, &info), info.map[1].max(1.0));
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
    let from = FieldSource {
        view: &view,
        track,
        climb: shown.climb.as_ref(),
        totals: &totals,
        units,
    };
    let Some(mut sv) = screen_view(screen, screens.config(), &from) else {
        return;
    };
    // The size of the values goes by the fields the screen has, also where
    // the column is too short for all of them.
    let fields = sv.fields.len();
    if screen != NaviScreen::Status {
        sv.fit(w, info.max_h.max(h));
    }
    if screen == NaviScreen::Status {
        let chars = sv.device.as_ref().map_or(0, |d| d.chars().count());
        let parts = StatusParts::fitting(w, info.max_h.max(h), view.damage.as_ref(), chars);
        if !parts.device {
            sv.device = None;
        }
        if !parts.weather {
            sv.fields.clear();
        }
        if let Some(mut b) = brief
            && b.0 == parts.groups
        {
            b.0 = !parts.groups;
        }
    }
    // The sizes follow the navi's width (smaller on a phone).
    let k = navi_scale(w);
    let (_, cell_w) = grid(w, sv.columns);
    let value_font = screen_value_font(w, sv.columns, fields);
    for (c, mut n) in &mut nodes.p5() {
        let on = c.0 < sv.fields.len();
        set_display(&mut n, on);
        if n.width != px(cell_w) {
            n.width = px(cell_w);
        }
    }
    for mut n in &mut nodes.p2() {
        set_display(&mut n, !sv.bars.is_empty());
        let bh = px(profile_height(w));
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
    let rising = heart.is_some_and(|h| h.rising());
    let cells: Vec<CellText> = sv
        .fields
        .iter()
        .map(|f| cell_text(f, value_font, k, cell_in))
        .collect();
    let set = |t: &mut Mut<Text>, font: &mut Mut<TextFont>, s: &str, size: f32| {
        if t.0 != s {
            t.0 = s.to_string();
        }
        if !matches!(font.font_size, FontSize::Px(p) if (p - size).abs() < 0.1) {
            font.font_size = size.into();
        }
    };
    // A cell this screen does not have keeps no text of the last one.
    let clear = |t: &mut Mut<Text>| {
        if !t.0.is_empty() {
            t.0.clear();
        }
    };
    for (l, mut t, mut font) in &mut texts.p0() {
        match cells.get(l.0) {
            Some(c) => set(&mut t, &mut font, &c.name, c.name_font),
            None => clear(&mut t),
        }
    }
    for (v, mut t, mut font, mut color) in &mut texts.p1() {
        if let Some((c, f)) = cells.get(v.0).zip(sv.fields.get(v.0)) {
            set(&mut t, &mut font, &f.value, c.value_font);
            let want = navi_unit::value_color(f.label, rising);
            if color.0 != want {
                color.0 = want;
            }
        } else {
            clear(&mut t);
        }
    }
    for (u, mut t, mut font) in &mut texts.p2() {
        match cells.get(u.0) {
            Some(c) => set(&mut t, &mut font, &c.unit, c.unit_font),
            None => clear(&mut t),
        }
    }
    for mut t in &mut texts.p3() {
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
        let room = cells.get(i.0).is_some_and(|c| icon_fits(&c.name, cell_in));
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
    // Never the whole width exactly: with a pixel ratio like 2.625 the
    // layout's sum came out a hair over it, the two columns became one and
    // the lower values were cut (a phone held sideways, 2026-12-23).
    let cell = |c: usize| {
        let room = (inner - 4.0 * (c as f32 - 1.0)) / c as f32;
        room.floor().min(room - 0.05)
    };
    let c = columns.max(1);
    if c >= 3 && cell(c) < 60.0 {
        (2, cell(2))
    } else {
        (c, cell(c))
    }
}

/// A field's texts in its cell, and their fonts.
#[derive(Debug, Clone, PartialEq)]
pub struct CellText {
    /// The name, with the unit where it stands there.
    pub name: String,
    pub name_font: f32,
    pub value_font: f32,
    /// The unit beside the value ("": it stands behind the name, or
    /// nowhere).
    pub unit: String,
    pub unit_font: f32,
}

/// The texts of field `f` in a cell with `room` UI px, its value at most
/// `most` px, on a navi of scale `k`: a long value (the ride time, "calm")
/// shrinks to its cell; a unit that would make it small stands behind the
/// name ([`navi_unit::unit_place`], the same rule as on the unit in VR).
pub fn cell_text(f: &NaviField, most: f32, k: f32, room: f32) -> CellText {
    let unit_font = unit_size(k, room);
    let font = |chars: usize, unit: bool| {
        let unit = if unit { f.unit.as_str() } else { "" };
        value_size(chars, unit, most, unit_font, room)
    };
    let with_unit = navi_unit::name_text(f.label, &f.unit, UnitPlace::Name);
    let fits = label_font(&with_unit, room) >= NAME_WITH_UNIT_MIN;
    let place = navi_unit::unit_place(&f.value, &f.unit, font, fits, VALUE_WITH_UNIT_MIN);
    let name = navi_unit::name_text(f.label, &f.unit, place);
    let beside = place == UnitPlace::Value;
    CellText {
        name_font: label_font(&name, room),
        name,
        value_font: font(f.value.chars().count(), beside),
        unit: if beside {
            f.unit.clone()
        } else {
            String::new()
        },
        unit_font,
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

/// The font of a value of `chars` characters: `font`, or as large as the
/// value fits beside its unit.
fn value_size(chars: usize, unit: &str, font: f32, unit_font: f32, room: f32) -> f32 {
    let unit_w = if unit.is_empty() {
        0.0
    } else {
        3.0 + unit.chars().count() as f32 * unit_font * 0.6
    };
    let chars = chars.max(1) as f32;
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

/// What the Status screen shows where its column is short (a phone held
/// sideways with damage on): nothing is cut off, the least important parts
/// are left out as a whole.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StatusParts {
    /// The device line.
    pub device: bool,
    /// The line of part groups ("Frame ok"); the notes name the damaged
    /// parts either way.
    pub groups: bool,
    /// The weather's row (the status line has it too).
    pub weather: bool,
}

impl StatusParts {
    pub const ALL: Self = Self {
        device: true,
        groups: true,
        weather: true,
    };

    /// The most that fits `room` UI px of height: without the device line,
    /// then without the part groups, then without the weather. Without
    /// damage there is nothing to leave out.
    pub fn fitting(
        width: f32,
        room: f32,
        damage: Option<&crate::damage_hud::DamageWidgetView>,
        device_chars: usize,
    ) -> Self {
        let mut p = Self::ALL;
        if damage.is_none() {
            return p;
        }
        for less in [
            |p: &mut Self| p.device = false,
            |p: &mut Self| p.groups = false,
            |p: &mut Self| p.weather = false,
        ] {
            if status_height(width, damage, device_chars, p) <= room {
                break;
            }
            less(&mut p);
        }
        p
    }
}

/// The Status screen's height (UI px) `width` wide: the damage
/// widget (damage on; its notes wrapped), the weather's row and the
/// device line of `device_chars` characters, as far as `parts` has them.
pub fn status_height(
    width: f32,
    damage: Option<&crate::damage_hud::DamageWidgetView>,
    device_chars: usize,
    parts: StatusParts,
) -> f32 {
    let inner = width - 10.0;
    let widget = damage.map_or(0.0, |d| {
        let h = if parts.groups {
            crate::damage_hud::wrapped_height(d, inner)
        } else {
            crate::damage_hud::wrapped_height(&d.brief(), inner)
        };
        h + 4.0
    });
    let row = if parts.weather {
        6.0 + LABEL_FONT * 1.2 + VALUE_FONT * 0.72 * 1.2 + 4.0
    } else {
        0.0
    };
    let per_line = ((inner - 10.0) / (11.0 * 0.6)).floor().max(1.0);
    let device_lines = (device_chars as f32 / per_line).ceil().max(1.0);
    let device = if parts.device {
        6.0 + LABEL_FONT * 1.2 + device_lines * 11.0 * 1.2
    } else {
        0.0
    };
    10.0 + widget + row + device
}

/// The scale of what a navi screen `width` UI px wide shows (1 at the
/// navi's full width).
fn navi_scale(width: f32) -> f32 {
    (width / crate::navi_map::MAP_W).clamp(0.55, 1.2)
}

/// The values' font on a screen `width` wide with `fields` fields in
/// `columns` columns.
fn screen_value_font(width: f32, columns: usize, fields: usize) -> f32 {
    let (cols, _) = grid(width, columns);
    let font = if columns >= 3 && cols < 3 {
        // Three columns put in two (a narrow navi).
        VALUE_FONT
    } else {
        value_font(fields, cols)
    };
    font * navi_scale(width)
}

/// The height of the Climb screen's profile on a screen `width` wide.
fn profile_height(width: f32) -> f32 {
    (96.0 * navi_scale(width)).round()
}

/// The height (UI px) of a screen of `fields` fields `width` wide (the
/// panel grows where the map's height is too little).
pub fn fields_height(width: f32, fields: usize) -> f32 {
    let columns = if fields <= 2 { 1 } else { 2 };
    grid_height(width, columns, fields, fields)
}

/// The height (UI px) of the first `shown` of `fields` fields in `columns`
/// columns, with the panel's padding.
fn grid_height(width: f32, columns: usize, fields: usize, shown: usize) -> f32 {
    let (cols, _) = grid(width, columns);
    let rows = shown.div_ceil(cols) as f32;
    let name = (LABEL_FONT * 1.2).max(CELL_ICON);
    let cell = 6.0 + name + screen_value_font(width, columns, fields) * 1.2;
    10.0 + rows * cell + (rows - 1.0).max(0.0) * 4.0
}

impl ScreenView {
    /// The height (UI px) of this field screen (not the Status screen:
    /// [`status_height`]) `width` wide, its values as large as with
    /// `fields` fields.
    fn height(&self, width: f32, fields: usize) -> f32 {
        let profile = if self.bars.is_empty() {
            0.0
        } else {
            profile_height(width) + 4.0
        };
        profile + grid_height(width, self.columns, fields, self.fields.len())
    }

    /// Leaves out as a whole what has no room in `room` UI px of height (a
    /// phone), as [`StatusParts`] does for the Status screen: on Climb the
    /// gradient first (the status line and the lights at the top show it),
    /// so the way and the time to the top share a row, then the profile; on
    /// a screen of fields its last row, then the one before.
    pub fn fit(&mut self, width: f32, room: f32) {
        let fields = self.fields.len();
        let (cols, _) = grid(width, self.columns);
        if !self.bars.is_empty() && self.height(width, fields) > room {
            if fields > cols {
                self.fields
                    .retain(|f| f.label != NaviValue::Gradient.label());
            }
            if self.height(width, fields) > room {
                self.bars.clear();
            }
        }
        while self.fields.len() > cols && self.height(width, fields) > room {
            let rows = self.fields.len().div_ceil(cols);
            self.fields.truncate((rows - 1) * cols);
        }
    }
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
                (update_screens, draw_screens, draw_top)
                    .chain()
                    .after(crate::navi_map::MapFitSet),
            );
        crate::navi_map::add_fit(&mut app);
        app.world_mut()
            .commands()
            .spawn(Node::default())
            .with_children(|d| {
                spawn_top(d);
                spawn_panel(d);
            });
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
            // The top row is on every screen, the map's too.
            let title = w
                .query_filtered::<&Text, With<ScreenTitle>>()
                .single(w)
                .unwrap();
            let at = NaviScreen::DEFAULT.iter().position(|x| *x == s).unwrap() + 1;
            assert_eq!(title.0, format!("{} {at}/5", s.title().to_uppercase()));
            if s == NaviScreen::Map {
                assert_eq!(panel, Display::None);
                continue;
            }
            assert_eq!(panel, Display::Flex, "{s:?}");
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

    /// A sample with a power and a speed only.
    fn at(power_w: f64, speed_mps: f64) -> Sample {
        Sample {
            power_w,
            speed_mps,
            ..Default::default()
        }
    }

    /// The parsing of the setting's words and the screens' names.
    #[test]
    fn the_words_parse() {
        for a in AutoSwitch::ALL {
            assert_eq!(AutoSwitch::parse(a.word()), Some(a));
        }
        assert_eq!(AutoSwitch::parse("sometimes"), None);
        assert_eq!(NaviScreen::parse("Totals"), Some(NaviScreen::Totals));
        assert_eq!(NaviScreen::parse("own8"), Some(NaviScreen::Own(8)));
        assert_eq!(NaviScreen::parse("own9"), None);
        let mut s = NaviScreens::default();
        assert_eq!(s.find("2"), Ok(NaviScreen::Ride));
        assert!(s.find("6").is_err());
        s.configure(|c| c.set_screens("own1,map")).unwrap();
        assert_eq!(s.find("1"), Ok(NaviScreen::Own(1)));
        assert!(s.find("ride").unwrap_err().contains("is off"));
        assert!(s.find("radar").unwrap_err().contains("own1, map"));
    }

    /// The totals: energy and averages over the ride time, a pause does
    /// not count, a ride joined in its middle is not guessed, a restart
    /// starts again.
    #[test]
    fn the_totals_integrate_the_ride_time() {
        let mut t = RideTotals::default();
        for i in 0..=600 {
            t.step(3000.0 + i as f64 * 0.1, at(200.0, 8.0));
        }
        assert!((t.energy_j - 12_000.0).abs() < 1.0, "{t:?}");
        assert!((t.average_power_w().unwrap() - 200.0).abs() < 0.1);
        assert!((t.average_speed_mps().unwrap() - 8.0).abs() < 0.01);
        // Paused (the time stands): nothing more.
        t.step(3060.0, at(400.0, 8.0));
        assert!((t.energy_j - 12_000.0).abs() < 1.0);
        // Restart.
        t.step(0.0, at(100.0, 8.0));
        assert_eq!(t.energy_j, 0.0);
        assert_eq!(t.average_power_w(), None);
        t.step(1.0, at(100.0, 8.0));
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
            ..Default::default()
        };
        for w in [120.0f32, 142.0, 156.0, 200.0, 240.0, 340.0] {
            let k = (w / crate::navi_map::MAP_W).clamp(0.55, 1.2);
            for u in [Units::Metric, Units::Imperial] {
                let from = FieldSource {
                    view: &v,
                    track: Some(&r),
                    climb: c.as_ref(),
                    totals: &totals,
                    units: u,
                };
                for s in &NaviScreen::DEFAULT[1..] {
                    let sv = screen_view(*s, &NaviConfig::default(), &from).unwrap();
                    let (cols, cell) = grid(w, sv.columns);
                    assert!(cell * cols as f32 + 4.0 * (cols - 1) as f32 <= w - 9.0);
                    for f in &sv.fields {
                        let c = cell_text(f, VALUE_FONT * k, k, cell - 10.0);
                        check_cell(&c, f, cell - 10.0, &format!("{w} {s:?} {u:?}"));
                    }
                }
                // Every value there is, in the two columns of 4, 6 and 8
                // fields and in the one of 1 and 2.
                for (cols, fields) in [(2, 4), (2, 6), (2, 8), (1, 1), (1, 2)] {
                    let (cols, cell) = grid(w, cols);
                    for value in NaviValue::ALL {
                        let f = from.field(value, 190);
                        let c = cell_text(&f, value_font(fields, cols) * k, k, cell - 10.0);
                        check_cell(&c, &f, cell - 10.0, &format!("{w} {fields} {u:?}"));
                    }
                }
            }
        }
    }

    /// The texts of a cell fit and can be read; the unit is on the screen,
    /// except where the value would be too small beside it.
    fn check_cell(c: &CellText, f: &NaviField, room: f32, what: &str) {
        let wide = |s: &str, font: f32| s.chars().count() as f32 * font * 0.6;
        let mut value = wide(&f.value, c.value_font);
        if !c.unit.is_empty() {
            value += 3.0 + wide(&c.unit, c.unit_font);
        }
        assert!(value <= room + 0.5, "{what}: {c:?} {value} of {room}");
        assert!(wide(&c.name, c.name_font) <= room + 0.5, "{what}: {c:?}");
        assert!(c.name_font >= 7.0, "{what}: {c:?} readable");
        // A phone's small cell: at least as large as the names, short
        // values larger (they were 8 px beside "km/h").
        let short = f.value.chars().count() <= 5;
        let least = if short { 12.0 } else { 8.0 };
        assert!(c.value_font >= least, "{what}: {c:?} {f:?} readable");
        let shown = !c.unit.is_empty() || c.name != f.label;
        assert!(shown || f.unit.is_empty() || room < 50.0, "{what}: {c:?}");
    }

    /// The title and the clock fit beside each other at every width of the
    /// navi, at a size that can be read.
    #[test]
    fn the_title_and_the_clock_fit() {
        let mut screens = NaviScreens::default();
        let all = "map,ride,climb,totals,status,own1,own2,own3,own4,own5,own6,own7,own8";
        screens.configure(|c| c.set_screens(all)).unwrap();
        for w in [120.0f32, 139.0, 156.0, 200.0, 240.0, 340.0] {
            for s in screens.screens() {
                for automatic in [false, true] {
                    let top = TopRow {
                        title: navi_unit::title(&screens, Some(s), automatic),
                        clock: "☼ 23:59".into(),
                        ..default()
                    };
                    let f = title_font(&top, w);
                    let chars = top.title.chars().count() + top.clock.chars().count() + 1;
                    assert!(chars as f32 * f * EM <= w - 4.0, "{w}: {top:?} at {f}");
                    assert!(f >= 8.5, "{w}: {top:?} at {f}");
                }
            }
        }
        // Standard screens: one size.
        let size = |title: &str, w| {
            let top = TopRow {
                title: title.into(),
                clock: "● 14:00".into(),
                ..default()
            };
            title_font(&top, w)
        };
        assert_eq!(size("RIDE 2/5", 139.0), size("STATUS 5/5", 139.0));
        assert_eq!(size("MAP 1/5", 240.0), TITLE_FONT);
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
            ..Default::default()
        };
        let track = v.track(ocw_core::RiderId(1));
        let climb = climb_ahead(track, 4830.0);
        let config = NaviConfig::default();
        let view_of = |s, v: &RideView, units| {
            let from = FieldSource {
                view: v,
                track: Some(v.track(ocw_core::RiderId(1))),
                climb: climb.as_ref(),
                totals: &totals,
                units,
            };
            screen_view(s, &config, &from)
        };
        let sv = |s, v: &RideView, u| view_of(s, v, u).unwrap();
        assert!(
            view_of(NaviScreen::Map, &v, Units::Metric).is_none(),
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
        let from = FieldSource {
            view: &v,
            track: Some(&r),
            climb: c.as_ref(),
            totals: &RideTotals::default(),
            units: Units::Metric,
        };
        let sv = screen_view(NaviScreen::Climb, &NaviConfig::default(), &from).unwrap();
        assert_eq!(
            sv.text(),
            "Gradient 7.0 % | To the top 91 m | Top in 1.3 km"
        );
        assert!(sv.bars.first().unwrap().0 < sv.bars.last().unwrap().0);
        assert!(sv.bars.iter().all(|(_, b)| *b == GradeBand::Hard));
    }

    /// H3: N goes through the rider's screens in their order, only the
    /// ones that are on; the numbers follow.
    #[test]
    fn n_cycles_the_rider_s_screens_only() {
        use NaviScreen::*;
        let mut s = NaviScreens::default();
        s.configure(|c| c.set_screens("own1,ride,map:off,climb:off,totals,status:off"))
            .unwrap();
        let mut visible = s.press(false);
        let mut seen = vec![s.shown(visible)];
        for _ in 0..4 {
            visible = s.press(visible);
            seen.push(s.shown(visible));
        }
        assert_eq!(
            seen,
            [Some(Own(1)), Some(Ride), Some(Totals), None, Some(Own(1))]
        );
        // One screen only: shown, hidden, shown.
        s.configure(|c| c.set_screens("totals")).unwrap();
        assert_eq!(s.shown(true), Some(Totals));
        assert!(!s.press(true));
        assert!(s.press(false));
        assert_eq!(s.shown(true), Some(Totals));
        // A refused list leaves the navi as it is.
        assert!(s.configure(|c| c.set_screens("radar")).is_err());
        assert_eq!(s.screens(), [Totals]);
    }

    /// H3: changing the settings while riding keeps the screen shown where
    /// it moves to; a screen switched off gives its place to the next.
    #[test]
    fn the_shown_screen_follows_the_settings() {
        use NaviScreen::*;
        let mut s = NaviScreens::default();
        s.choose(Totals);
        s.configure(|c| c.set_screens("totals,map,ride,climb,status"))
            .unwrap();
        assert_eq!(s.shown(true), Some(Totals), "moved to the front");
        s.configure(|c| c.set_screens("totals:off,map,ride,climb,status"))
            .unwrap();
        assert_eq!(s.shown(true), Some(Map), "off: the next one");
        s.choose(Status);
        s.configure(|c| c.set_screens("map")).unwrap();
        assert_eq!(s.shown(true), Some(Map), "the last ones off");
    }

    /// H3: a screen that is off does not show by itself either, and
    /// switching it off ends a switch to it.
    #[test]
    fn a_screen_that_is_off_never_switches_on_by_itself() {
        use NaviScreen::*;
        let r = climb_route(800.0, 0.06);
        let mut s = NaviScreens::default();
        s.configure(|c| c.set_screens("map,ride,climb:off,status:off"))
            .unwrap();
        s.update(1.0, true, true, climb_ahead(&r, 1000.0), 1000.0);
        assert_eq!(s.shown(true), Some(Map));
        assert!(!s.switched());
        let mut s = NaviScreens::default();
        s.update(1.0, true, true, climb_ahead(&r, 1000.0), 1000.0);
        assert_eq!(s.shown(true), Some(Status));
        s.configure(|c| c.set_screens("map,ride,climb,status:off"))
            .unwrap();
        assert_eq!(s.shown(true), Some(Climb), "the climb's switch stays");
        s.configure(|c| c.set_screens("map,ride")).unwrap();
        assert_eq!(s.shown(true), Some(Map));
        assert!(!s.switched());
    }

    /// H3: the fields a screen shows are the ones chosen, in their order;
    /// one and two fields have the whole width.
    #[test]
    fn a_screen_shows_the_chosen_fields() {
        let mut v = full_view();
        v.rider_mass_kg = Some(70.0);
        v.position = Some((47.1, 9.5, 1234.4));
        let mut config = NaviConfig::default();
        config
            .set_fields(NaviScreen::Ride, "power_kg,heart_zone,altitude,to_go")
            .unwrap();
        config.set_fields(NaviScreen::Own(1), "power").unwrap();
        let totals = RideTotals::default();
        let from = FieldSource {
            view: &v,
            track: None,
            climb: None,
            totals: &totals,
            units: Units::Metric,
        };
        let sv = |s| screen_view(s, &config, &from).unwrap();
        assert_eq!(
            sv(NaviScreen::Ride).text(),
            "W per kg 3.5 W/kg | Heart zone 3 of 5 | Altitude 1234 m | To go 31.7 km"
        );
        assert_eq!(sv(NaviScreen::Ride).columns, 2);
        assert_eq!(sv(NaviScreen::Own(1)).text(), "Power 245 W");
        assert_eq!(sv(NaviScreen::Own(1)).columns, 1);
        assert_eq!(sv(NaviScreen::Own(2)).fields.len(), 4, "its default");
        // Nothing to show (no workout, no climb, not a second ridden): a
        // dash, never a missing field.
        for value in [
            NaviValue::Target,
            NaviValue::StepLeft,
            NaviValue::WorkoutLeft,
            NaviValue::ToTop,
            NaviValue::PowerNorm,
            NaviValue::SpeedAvg,
            NaviValue::HeartAvg,
        ] {
            assert_eq!(from.field(value, 190).value, NONE, "{value:?}");
        }
        // The other riders near: one beside, one 400 m on.
        let mut other = v.riders[0].clone();
        other.is_local = false;
        other.id = ocw_core::RiderId(2);
        other.state.distance += 5.0;
        let mut far = other.clone();
        far.id = ocw_core::RiderId(3);
        far.state.distance += 400.0;
        v.riders.extend([other, far]);
        let from = FieldSource {
            view: &v,
            track: None,
            climb: None,
            totals: &totals,
            units: Units::Metric,
        };
        assert_eq!(from.field(NaviValue::Riders, 190).text(), "Riders 1 near");
    }

    /// A short column on a phone: parts leave as a whole, in order.
    #[test]
    fn a_short_field_screen_leaves_parts_out() {
        let field = |v: NaviValue| NaviField::new(v.label(), None, "7.6".into(), "");
        let climb = || ScreenView {
            fields: [NaviValue::Gradient, NaviValue::ToTop, NaviValue::TopIn]
                .map(field)
                .to_vec(),
            columns: 3,
            bars: vec![(0.5, GradeBand::Hard); BARS],
            ..Default::default()
        };
        let names = |s: &ScreenView| s.fields.iter().map(|f| f.label).collect::<Vec<_>>();
        for w in [121.0, 139.0, 156.0] {
            let full = climb().height(w, 3);
            let mut last = 4;
            for room in (90..400).rev().map(|r| r as f32) {
                let mut s = climb();
                s.fit(w, room);
                assert!(s.height(w, 3) <= room, "{w} in {room}: {s:?}");
                let parts = s.fields.len() + usize::from(!s.bars.is_empty());
                assert_eq!(parts == 4, room >= full, "{w} in {room}");
                assert!(parts <= last);
                last = parts;
                if parts < 4 {
                    assert_eq!(names(&s), ["To the top", "Top in"], "{w} in {room}");
                }
            }
            assert_eq!(last, 2, "{w}: the profile left last");
        }
        // The desktop's three side by side: no row to save, the profile goes.
        let mut s = climb();
        s.fit(240.0, 100.0);
        assert_eq!((s.fields.len(), s.bars.len()), (3, 0));
        // Eight fields: whole rows from the end.
        let all = || ScreenView {
            fields: NaviValue::ALL[..8].iter().map(|v| field(*v)).collect(),
            columns: 2,
            ..Default::default()
        };
        for room in (90..400).map(|r| r as f32) {
            let mut s = all();
            s.fit(156.0, room);
            assert!(
                s.fields.len() % 2 == 0 && s.height(156.0, 8) <= room,
                "{room}"
            );
            assert_eq!(s.fields[..], all().fields[..s.fields.len()]);
        }
    }

    #[test]
    fn the_heart_rate_zones() {
        for (bpm, zone) in [
            (90.0, 1),
            (114.0, 2),
            (133.0, 3),
            (152.0, 4),
            (171.0, 5),
            (200.0, 5),
        ] {
            assert_eq!(heart_zone(bpm, 190), zone, "{bpm}");
        }
    }

    /// H3: the short averages, the normalised power, the highest speed,
    /// the averages of what a sensor sends.
    #[test]
    fn the_averages_of_the_power() {
        let mut t = RideTotals::default();
        // A minute at 200 W, then 5 s at 400 W (60 frames a second).
        let mut n = 0;
        let mut ride = |t: &mut RideTotals, s: f64, power_w: f64, cadence: Option<f64>| {
            for _ in 0..(s * 60.0) as usize {
                n += 1;
                t.step(
                    f64::from(n) / 60.0,
                    Sample {
                        power_w,
                        speed_mps: power_w / 25.0,
                        cadence_rpm: cadence,
                        heart_rate_bpm: Some(power_w * 0.5),
                        ..Default::default()
                    },
                );
            }
        };
        ride(&mut t, 60.0, 200.0, Some(90.0));
        for w in [3.0, 10.0, 30.0] {
            assert!((t.power_over_w(w).unwrap() - 200.0).abs() < 0.1, "{w}");
        }
        assert!((t.normalised_power_w().unwrap() - 200.0).abs() < 0.1);
        ride(&mut t, 5.0, 400.0, Some(0.0));
        assert!((t.power_over_w(3.0).unwrap() - 400.0).abs() < 1.0);
        assert!((t.power_over_w(10.0).unwrap() - 300.0).abs() < 2.0);
        let np = t.normalised_power_w().unwrap();
        assert!(np > 200.5 && np < 235.0, "{np}");
        assert!((t.max_speed_mps - 16.0).abs() < 1e-9);
        assert!(
            (t.average_cadence_rpm().unwrap() - 90.0).abs() < 0.01,
            "coasting is not counted"
        );
        assert!((t.average_heart_rate_bpm().unwrap() - 107.7).abs() < 0.2);
        assert!(t.recent.len() < 400, "{}", t.recent.len());
    }

    /// H3: a lap starts with a workout's step, an event's part or a loop's
    /// next round – joining an event is none, and in an event its own
    /// parts count.
    #[test]
    fn the_laps() {
        let mut t = RideTotals::default();
        let mut s = 0.0;
        let mut ride = |t: &mut RideTotals, secs: u32, power_w: f64, lap: LapMark| {
            for _ in 0..secs {
                s += 1.0;
                let now = Sample {
                    power_w,
                    speed_mps: 8.0,
                    lap,
                    ..Default::default()
                };
                t.step(s, now);
            }
        };
        let round = |r| LapMark {
            round: Some(r),
            ..Default::default()
        };
        ride(&mut t, 61, 200.0, round(0));
        assert_eq!((t.lap(), t.lap_s()), (1, 60.0));
        ride(&mut t, 10, 300.0, round(1));
        assert_eq!((t.lap(), t.lap_s()), (2, 10.0));
        assert!((t.lap_power_w().unwrap() - 300.0).abs() < 1e-6);
        let event = |e, r| LapMark {
            event: Some(e),
            round: Some(r),
            ..Default::default()
        };
        ride(&mut t, 5, 200.0, event((7, 0), 1));
        assert_eq!(t.lap(), 2, "joined");
        ride(&mut t, 5, 200.0, event((7, 1), 1));
        ride(&mut t, 5, 200.0, event((7, 1), 2));
        assert_eq!(t.lap(), 3, "the start; the round is the event's");
        let step = |i| LapMark {
            workout_step: Some(i),
            ..Default::default()
        };
        ride(&mut t, 5, 200.0, step(0));
        ride(&mut t, 5, 200.0, step(1));
        assert_eq!((t.lap(), t.lap_s()), (5, 5.0));
        // A restart starts again.
        t.step(0.0, at(200.0, 8.0));
        assert_eq!((t.lap(), t.lap_s()), (1, 0.0));
    }
}
