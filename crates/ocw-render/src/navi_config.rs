//! What the navi's screens show (spec 3.2 *The status line and the navi
//! screens*, stage H3): which screens there are, in which order, which of
//! them N cycles through, how many fields a field screen has and what each
//! field shows. Pure (no Bevy): the settings registry reads and writes it
//! as text (`display.navi_screens`, `display.navi_ride`, …), the menu edits
//! it, the navi ([`crate::navi_screens`]) draws it, and the VR bike
//! computer can show the same screens (H4).
//!
//! - **The screens** ([`parse_screens`]): their names in their order with
//!   commas, a screen that is off with `:off` ("map,ride,climb:off,…").
//!   The five standard screens are always in the list (one that is
//!   missing in the text is off, at the end); up to [`OWN_SCREENS`] own
//!   screens can be added. At least one screen is always on.
//! - **The fields** ([`parse_fields`]): Ride, Totals and the own screens
//!   are grids of 1, 2, 4, 6 or 8 fields ([`LAYOUTS`]), each showing one
//!   of the [`NaviValue`]s. Map, Climb and Status are drawn pages with
//!   their own content: on or off and their place only.

use std::collections::BTreeMap;

use crate::navi_screens::NaviScreen;

/// How many own screens the rider can add.
pub const OWN_SCREENS: u8 = 8;

/// How many fields a field screen can have.
pub const LAYOUTS: [usize; 5] = [1, 2, 4, 6, 8];

/// The most fields a screen has.
pub const MAX_FIELDS: usize = 8;

/// The maximum heart rate the zones are worked out from, unless set.
pub const DEFAULT_MAX_HEART_RATE: u32 = 190;

/// The groups the values are listed in (the menu's lists stay short).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueGroup {
    Speed,
    Power,
    Body,
    Climbing,
    Laps,
    Around,
}

impl ValueGroup {
    pub const ALL: [ValueGroup; 6] = [
        ValueGroup::Speed,
        ValueGroup::Power,
        ValueGroup::Body,
        ValueGroup::Climbing,
        ValueGroup::Laps,
        ValueGroup::Around,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ValueGroup::Speed => "Speed and distance",
            ValueGroup::Power => "Power",
            ValueGroup::Body => "Cadence and heart",
            ValueGroup::Climbing => "Climbing",
            ValueGroup::Laps => "Laps and workout",
            ValueGroup::Around => "Time, weather, riders",
        }
    }

    /// The group's values in their order.
    pub fn values(self) -> impl Iterator<Item = NaviValue> {
        NaviValue::ALL
            .into_iter()
            .filter(move |v| v.group() == self)
    }
}

/// The table of the values: variant, the settings' word, the menu's name,
/// the label on the navi (at most 10 characters: readable on the smallest
/// navi), the group.
macro_rules! values {
    ($($(#[$m:meta])* $v:ident $word:literal $name:literal $label:literal $group:ident;)*) => {
        /// What a field can show.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum NaviValue { $($(#[$m])* $v),* }

        impl NaviValue {
            /// All of them, group by group.
            pub const ALL: [NaviValue; [$($word),*].len()] = [$(NaviValue::$v),*];

            /// The word in the settings and the console.
            pub fn word(self) -> &'static str {
                match self { $(NaviValue::$v => $word),* }
            }

            /// The name in the menu.
            pub fn name(self) -> &'static str {
                match self { $(NaviValue::$v => $name),* }
            }

            /// The small label on the navi.
            pub fn label(self) -> &'static str {
                match self { $(NaviValue::$v => $label),* }
            }

            pub fn group(self) -> ValueGroup {
                match self { $(NaviValue::$v => ValueGroup::$group),* }
            }
        }
    };
}

values! {
    Speed "speed" "Speed" "Speed" Speed;
    SpeedAvg "speed_avg" "Average speed" "Avg speed" Speed;
    SpeedMax "speed_max" "Highest speed" "Max speed" Speed;
    Distance "distance" "Distance ridden" "Distance" Speed;
    /// Only with a route loaded, else a dash.
    ToGo "to_go" "Distance to go" "To go" Speed;
    Power "power" "Power" "Power" Power;
    Power3s "power_3s" "Power, 3 s average" "Power 3 s" Power;
    Power10s "power_10s" "Power, 10 s average" "Power 10 s" Power;
    PowerAvg "power_avg" "Average power" "Avg power" Power;
    /// From the 30 s averages (after 30 s of riding).
    PowerNorm "power_norm" "Normalised power" "Norm power" Power;
    PowerKg "power_kg" "Power per kg" "W per kg" Power;
    Cadence "cadence" "Cadence" "Cadence" Body;
    /// While pedalling.
    CadenceAvg "cadence_avg" "Average cadence" "Avg cad." Body;
    HeartRate "heart_rate" "Heart rate" "Heart rate" Body;
    /// 1 to 5 of the maximum heart rate.
    HeartZone "heart_zone" "Heart rate zone" "Heart zone" Body;
    HeartAvg "heart_avg" "Average heart rate" "Avg heart" Body;
    Energy "energy" "Energy" "Energy" Body;
    Gradient "gradient" "Gradient" "Gradient" Climbing;
    Climbed "climbed" "Climbed" "Climbed" Climbing;
    Altitude "altitude" "Altitude" "Altitude" Climbing;
    ToTop "to_top" "Height to the top" "To the top" Climbing;
    TopIn "top_in" "Distance to the top" "Top in" Climbing;
    Lap "lap" "Lap number" "Lap" Laps;
    LapTime "lap_time" "Lap time" "Lap time" Laps;
    LapPower "lap_power" "Lap's average power" "Lap power" Laps;
    Target "target" "Workout: target power" "Target" Laps;
    StepLeft "step_left" "Workout: step's time left" "Step left" Laps;
    WorkoutLeft "workout_left" "Workout: time left" "Work left" Laps;
    RideTime "time" "Ride time" "Ride time" Around;
    Clock "clock" "Clock" "Clock" Around;
    Temperature "temperature" "Temperature" "Temp" Around;
    Wind "wind" "Wind" "Wind" Around;
    Rain "rain" "Rain or snow" "Rain" Around;
    /// Other riders within [`crate::navi_screens::NEAR_M`].
    Riders "riders" "Riders nearby" "Riders" Around;
}

impl NaviValue {
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        Self::ALL
            .into_iter()
            .find(|v| v.word().eq_ignore_ascii_case(s))
    }

    /// The value `dir` steps on in [`Self::ALL`] (wrapping).
    pub fn step(self, dir: i32) -> Self {
        let n = Self::ALL.len() as i32;
        let at = Self::ALL.iter().position(|v| *v == self).unwrap_or(0) as i32;
        Self::ALL[(at + dir.signum()).rem_euclid(n) as usize]
    }
}

/// The screens in their order, each with whether N shows it.
pub type Screens = Vec<(NaviScreen, bool)>;

/// The standard screens, all on.
pub fn default_screens() -> Screens {
    NaviScreen::DEFAULT.map(|s| (s, true)).to_vec()
}

/// Reads "map,ride,climb:off,own1": an unknown or repeated name and a list
/// with every screen off are errors (the caller keeps the default); a
/// standard screen that is missing is off, at the end.
pub fn parse_screens(text: &str) -> Result<Screens, String> {
    let mut out = Screens::new();
    for part in text.split(',').map(str::trim) {
        let (name, on) = match part.split_once(':') {
            None => (part, true),
            Some((n, w)) if w.trim().eq_ignore_ascii_case("off") => (n, false),
            Some((n, w)) if w.trim().eq_ignore_ascii_case("on") => (n, true),
            Some((_, w)) => return Err(format!("only :off after a screen's name, not :{w}")),
        };
        let s = NaviScreen::parse(name).ok_or_else(|| {
            format!("no navi screen {name:?} (map, ride, climb, totals, status, own1 - own8)")
        })?;
        if out.iter().any(|(x, _)| *x == s) {
            return Err(format!("the navi screen {} is in the list twice", s.word()));
        }
        out.push((s, on));
    }
    for s in NaviScreen::DEFAULT {
        if !out.iter().any(|(x, _)| *x == s) {
            out.push((s, false));
        }
    }
    if out.iter().all(|(_, on)| !on) {
        return Err("at least one navi screen must be on (N hides the navi)".into());
    }
    Ok(out)
}

/// The list as text ([`parse_screens`] reads it).
pub fn screens_text(screens: &[(NaviScreen, bool)]) -> String {
    screens
        .iter()
        .map(|(s, on)| format!("{}{}", s.word(), if *on { "" } else { ":off" }))
        .collect::<Vec<_>>()
        .join(",")
}

/// `screens` with `s` on or off; `None`: it is the last one on and stays.
pub fn with_shown(screens: &[(NaviScreen, bool)], s: NaviScreen, on: bool) -> Option<Screens> {
    let mut out = screens.to_vec();
    match out.iter_mut().find(|(x, _)| *x == s) {
        Some(e) => e.1 = on,
        None => out.push((s, on)),
    }
    out.iter().any(|(_, on)| *on).then_some(out)
}

/// `screens` with `s` one place earlier (`dir` < 0) or later; `None`: it
/// is at the end already.
pub fn moved(screens: &[(NaviScreen, bool)], s: NaviScreen, dir: i32) -> Option<Screens> {
    let at = screens.iter().position(|(x, _)| *x == s)?;
    let to = at.checked_add_signed(dir.signum() as isize)?;
    if to >= screens.len() || to == at {
        return None;
    }
    let mut out = screens.to_vec();
    out.swap(at, to);
    Some(out)
}

/// `screens` with one more own screen at the end (on), and which;
/// `None`: all [`OWN_SCREENS`] are there.
pub fn with_own(screens: &[(NaviScreen, bool)]) -> Option<(NaviScreen, Screens)> {
    let s = (1..=OWN_SCREENS)
        .map(NaviScreen::Own)
        .find(|s| !screens.iter().any(|(x, _)| x == s))?;
    let mut out = screens.to_vec();
    out.push((s, true));
    Some((s, out))
}

/// `screens` without the own screen `s`; `None`: not an own screen, or the
/// last one on.
pub fn without(screens: &[(NaviScreen, bool)], s: NaviScreen) -> Option<Screens> {
    if !matches!(s, NaviScreen::Own(_)) {
        return None;
    }
    let out: Screens = screens.iter().copied().filter(|(x, _)| *x != s).collect();
    out.iter().any(|(_, on)| *on).then_some(out)
}

/// Reads "speed,power,cadence,heart_rate": 1, 2, 4, 6 or 8 values; an
/// unknown value or another number is an error (the caller keeps the
/// default).
pub fn parse_fields(text: &str) -> Result<Vec<NaviValue>, String> {
    let out = text
        .split(',')
        .map(|w| {
            NaviValue::parse(w).ok_or_else(|| format!("no navi field {:?} ({})", w.trim(), words()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if LAYOUTS.contains(&out.len()) {
        Ok(out)
    } else {
        Err(format!(
            "a navi screen has 1, 2, 4, 6 or 8 fields, not {}",
            out.len()
        ))
    }
}

/// The fields as text ([`parse_fields`] reads it).
pub fn fields_text(fields: &[NaviValue]) -> String {
    fields
        .iter()
        .map(|v| v.word())
        .collect::<Vec<_>>()
        .join(",")
}

/// All values' words with commas.
pub fn words() -> String {
    NaviValue::ALL.map(NaviValue::word).join(", ")
}

/// The fields a field screen has unless set; empty for the drawn pages
/// (Map, Climb, Status), which have none to choose.
pub fn default_fields(s: NaviScreen) -> &'static [NaviValue] {
    use NaviValue as V;
    match s {
        NaviScreen::Ride => &[
            V::Speed,
            V::Power,
            V::Cadence,
            V::HeartRate,
            V::Gradient,
            V::RideTime,
        ],
        NaviScreen::Totals => &[
            V::Distance,
            V::Climbed,
            V::SpeedAvg,
            V::PowerAvg,
            V::Energy,
            V::Clock,
        ],
        NaviScreen::Own(_) => &[V::Power3s, V::HeartRate, V::Cadence, V::RideTime],
        NaviScreen::Map | NaviScreen::Climb | NaviScreen::Status => &[],
    }
}

/// `fields` of screen `s` with `n` fields: the last ones go, new ones are
/// the screen's default there, else the next value not shown yet.
pub fn with_layout(s: NaviScreen, fields: &[NaviValue], n: usize) -> Vec<NaviValue> {
    let mut out: Vec<NaviValue> = fields.iter().copied().take(n).collect();
    while out.len() < n {
        let free = |v: &NaviValue| !out.contains(v);
        let next = default_fields(s)
            .get(out.len())
            .copied()
            .filter(free)
            .or_else(|| default_fields(s).iter().copied().find(free))
            .or_else(|| NaviValue::ALL.into_iter().find(free))
            .unwrap_or(NaviValue::Speed);
        out.push(next);
    }
    out
}

/// The layout `dir` steps on from `n` fields (`None`: at the end).
pub fn next_layout(n: usize, dir: i32) -> Option<usize> {
    if dir < 0 {
        LAYOUTS.into_iter().rev().find(|l| *l < n)
    } else {
        LAYOUTS.into_iter().find(|l| *l > n)
    }
}

/// The navi's configuration: always valid (at least one screen on).
#[derive(Debug, Clone, PartialEq)]
pub struct NaviConfig {
    screens: Screens,
    /// The field screens that differ from [`default_fields`].
    fields: BTreeMap<NaviScreen, Vec<NaviValue>>,
    /// The rider's maximum heart rate (the zones').
    pub max_heart_rate: u32,
}

impl Default for NaviConfig {
    fn default() -> Self {
        Self {
            screens: default_screens(),
            fields: BTreeMap::new(),
            max_heart_rate: DEFAULT_MAX_HEART_RATE,
        }
    }
}

impl NaviConfig {
    /// Every screen in its order, also those that are off.
    pub fn screens(&self) -> &[(NaviScreen, bool)] {
        &self.screens
    }

    /// The screens N cycles through, in their order (never empty).
    pub fn shown(&self) -> Vec<NaviScreen> {
        self.screens
            .iter()
            .filter(|(_, on)| *on)
            .map(|(s, _)| *s)
            .collect()
    }

    pub fn is_shown(&self, s: NaviScreen) -> bool {
        self.screens.contains(&(s, true))
    }

    /// What screen `s` shows in its fields (none on the drawn pages).
    pub fn fields(&self, s: NaviScreen) -> &[NaviValue] {
        self.fields
            .get(&s)
            .map_or_else(|| default_fields(s), Vec::as_slice)
    }

    /// Sets the screens from their text; an error changes nothing.
    pub fn set_screens(&mut self, text: &str) -> Result<(), String> {
        self.screens = parse_screens(text)?;
        Ok(())
    }

    /// Sets the fields of screen `s` from their text; an error changes
    /// nothing.
    pub fn set_fields(&mut self, s: NaviScreen, text: &str) -> Result<(), String> {
        if default_fields(s).is_empty() {
            return Err(format!("the {} screen has no fields to choose", s.word()));
        }
        self.fields.insert(s, parse_fields(text)?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use NaviScreen::*;

    #[test]
    fn the_values_are_a_consistent_table() {
        assert!((30..=36).contains(&NaviValue::ALL.len()));
        let mut words = std::collections::BTreeSet::new();
        for v in NaviValue::ALL {
            assert!(words.insert(v.word()), "{v:?}: the word twice");
            assert_eq!(NaviValue::parse(v.word()), Some(v));
            assert!(v.label().chars().count() <= 10, "{v:?}: {}", v.label());
            assert!(v.name().is_ascii());
            assert_eq!(v.step(1).step(-1), v);
        }
        // The menu lists a group with Back on one page.
        let mut n = 0;
        for g in ValueGroup::ALL {
            let c = g.values().count();
            assert!((1..=6).contains(&c), "{g:?}: {c}");
            n += c;
        }
        assert_eq!(n, NaviValue::ALL.len());
        assert_eq!(NaviValue::parse("moon_phase"), None);
    }

    #[test]
    fn the_screens_keep_their_order_and_what_is_off() {
        let c = NaviConfig::default();
        assert_eq!(c.shown(), NaviScreen::DEFAULT);
        assert_eq!(screens_text(c.screens()), "map,ride,climb,totals,status");
        let mut c = NaviConfig::default();
        c.set_screens(" Own2, ride , map:off,climb,totals:off,status")
            .unwrap();
        assert_eq!(c.shown(), [Own(2), Ride, Climb, Status]);
        let text = screens_text(c.screens());
        assert_eq!(text, "own2,ride,map:off,climb,totals:off,status");
        assert_eq!(parse_screens(&text).unwrap(), c.screens());
        // A standard screen not in the list is off, at the end: the menu
        // can bring it back.
        c.set_screens("totals,map").unwrap();
        assert_eq!(
            screens_text(c.screens()),
            "totals,map,ride:off,climb:off,status:off"
        );
    }

    /// An unknown name (a screen of a newer version, a typing mistake), a
    /// screen twice and no screen on are errors, and nothing changes.
    #[test]
    fn a_wrong_list_is_refused_and_changes_nothing() {
        let mut c = NaviConfig::default();
        for bad in [
            "",
            "map,radar",
            "map,ride,map",
            "map:maybe",
            "own9",
            "own0",
            "map:off,ride:off",
            "map:off,ride:off,climb:off,totals:off,status:off",
        ] {
            assert!(c.set_screens(bad).is_err(), "{bad:?}");
        }
        for bad in ["", "speed,flux", "speed,power,cadence", "speed,"] {
            assert!(c.set_fields(Ride, bad).is_err(), "{bad:?}");
        }
        assert!(c.set_fields(Map, "speed").is_err(), "no fields there");
        assert_eq!(c, NaviConfig::default());
    }

    #[test]
    fn the_last_screen_on_stays_on() {
        let mut s = default_screens();
        for x in [Map, Ride, Climb, Totals] {
            s = with_shown(&s, x, false).unwrap();
        }
        assert_eq!(with_shown(&s, Status, false), None);
        // An own screen as the last one can be neither hidden nor removed.
        let (own, s) = with_own(&s).unwrap();
        assert_eq!(own, Own(1));
        let s = with_shown(&s, Status, false).unwrap();
        assert_eq!(with_shown(&s, own, false), None);
        assert_eq!(without(&s, own), None);
        assert_eq!(without(&s, Map), None, "a standard screen only goes off");
        let s = with_shown(&s, Map, true).unwrap();
        assert_eq!(without(&s, own).unwrap().len(), 5);
    }

    #[test]
    fn screens_move_and_own_ones_are_added() {
        let s = default_screens();
        assert_eq!(moved(&s, Map, -1), None);
        assert_eq!(moved(&s, Status, 1), None);
        let m = moved(&s, Status, -1).unwrap();
        assert_eq!(screens_text(&m), "map,ride,climb,status,totals");
        assert_eq!(moved(&m, Status, 1).unwrap(), s);
        let mut s = s;
        for i in 1..=OWN_SCREENS {
            let (own, next) = with_own(&s).unwrap();
            assert_eq!(own, Own(i));
            s = next;
        }
        assert_eq!(with_own(&s), None, "eight at most");
        // The number that is free comes first.
        let s = without(&s, Own(3)).unwrap();
        assert_eq!(with_own(&s).unwrap().0, Own(3));
    }

    #[test]
    fn the_layouts_keep_the_first_fields() {
        let ride = default_fields(Ride);
        let four = with_layout(Ride, ride, 4);
        assert_eq!(four, ride[..4]);
        assert_eq!(with_layout(Ride, &four, 6), ride, "and back");
        let eight = with_layout(Ride, ride, 8);
        assert_eq!(eight[..6], *ride);
        let mut once = eight.clone();
        once.dedup();
        assert_eq!(once.len(), 8, "{eight:?}");
        assert_eq!(parse_fields(&fields_text(&eight)).unwrap(), eight);
        for (n, down, up) in [
            (1, None, Some(2)),
            (2, Some(1), Some(4)),
            (6, Some(4), Some(8)),
            (8, Some(6), None),
        ] {
            assert_eq!(next_layout(n, -1), down);
            assert_eq!(next_layout(n, 1), up);
        }
        for s in NaviScreen::DEFAULT.into_iter().chain([Own(1)]) {
            let n = default_fields(s).len();
            assert!(n == 0 || LAYOUTS.contains(&n), "{s:?}: {n}");
        }
        // One page only is a valid navi.
        assert_eq!(parse_fields("power_3s").unwrap(), [NaviValue::Power3s]);
    }
}
