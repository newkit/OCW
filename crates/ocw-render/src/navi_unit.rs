//! What the navi on the screen and the bike computer in VR have in common
//! (spec 3.2 *One device*): they are the same device, drawn twice – in the
//! window's lower right corner ([`crate::navi_map`],
//! [`crate::navi_screens`]) and on the handlebar in a headset
//! ([`crate::vr::computer_view`]). The screens, their fields and values
//! are [`crate::navi_screens`]' for both; here is the rest that must not
//! differ: the row on top with the screen's name and the clock, the lights
//! of the gradient, the next turn, where a unit stands, the colours.
//!
//! A change here reaches both. What stays different has its reason in the
//! spec: a headset shows far fewer pixels per degree, so the unit there has
//! larger letters, and it has no status line above it.

use bevy::prelude::*;
use ocw_map::navi::Banner;
use ocw_world::GradeBand;

use crate::RideView;
use crate::hud::{Units, band_color};
use crate::navi_config::NaviValue;
use crate::navi_screens::{FieldSource, NaviScreen, NaviScreens};

// ---------------------------------------------------------------------
// The colours
// ---------------------------------------------------------------------

/// Behind the fields, a field's own ground.
pub const GROUND: Color = Color::srgb(0.06, 0.07, 0.08);
pub const CELL: Color = Color::srgb(0.11, 0.12, 0.14);
/// Names, units, the screen's title; values and the clock.
pub const LABEL: Color = Color::srgb(0.66, 0.71, 0.74);
pub const VALUE: Color = Color::srgb(0.96, 0.97, 0.98);
/// The next turn's banner by day and at night, and the street on it.
pub const TURN_DAY: Color = Color::srgb(0.05, 0.36, 0.25);
pub const TURN_NIGHT: Color = Color::srgb(0.04, 0.20, 0.15);
pub const STREET: Color = Color::srgb(0.86, 0.93, 0.89);
/// A light that is off.
pub const LIGHT_OFF: Color = Color::srgb(0.20, 0.22, 0.24);

/// The banner's ground.
pub fn turn_ground(night: bool) -> Color {
    if night { TURN_NIGHT } else { TURN_DAY }
}

/// The colour of a field's value: the heart rate in the HUD's pink while it
/// rises (spec 3.2 *Heart rate*).
pub fn value_color(label: &str, heart_rising: bool) -> Color {
    if heart_rising && label == NaviValue::HeartRate.label() {
        let p = crate::heart_hud::PINK;
        Color::srgb(p[0], p[1], p[2])
    } else {
        VALUE
    }
}

// ---------------------------------------------------------------------
// The top row
// ---------------------------------------------------------------------

/// The lights of the gradient, and how much of it one stands for (%).
pub const LIGHTS: usize = 7;
pub const LIGHT_PERCENT: f64 = 2.0;

/// The gradient as a row of [`LIGHTS`] coloured lights: one per
/// [`LIGHT_PERCENT`] up or down, at least one, all in the colour of the
/// gradient's band (the elevation profile's). All off without a road under
/// the rider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Lights {
    pub lit: usize,
    pub band: Option<GradeBand>,
}

impl Lights {
    /// `grade`: rise over run.
    pub fn at(grade: Option<f64>) -> Self {
        grade.map_or_else(Self::default, |g| Self {
            lit: ((g.abs() * 100.0 / LIGHT_PERCENT).ceil() as usize).clamp(1, LIGHTS),
            band: Some(GradeBand::of(g)),
        })
    }

    /// The colour of light `i`.
    pub fn color(&self, i: usize) -> Color {
        match self.band {
            Some(b) if i < self.lit => band_color(b, false),
            _ => LIGHT_OFF,
        }
    }
}

/// The row over every screen: its name, the clock, the lights.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TopRow {
    pub title: String,
    pub clock: String,
    pub lights: Lights,
}

/// The top row of `screen` (`None`: the step after the last screen);
/// `automatic`: the navi switched to it by itself.
pub fn top_row(
    screens: &NaviScreens,
    screen: Option<NaviScreen>,
    automatic: bool,
    from: &FieldSource,
) -> TopRow {
    let grade = from
        .view
        .local()
        .zip(from.track)
        .map(|(l, t)| t.sample(l.state.distance).grade);
    TopRow {
        title: title(screens, screen, automatic),
        clock: clock(from.view),
        lights: Lights::at(grade),
    }
}

/// The title: "RIDE 2/5", shown by itself "CLIMB AUTO"; hidden nothing.
pub fn title(screens: &NaviScreens, screen: Option<NaviScreen>, automatic: bool) -> String {
    let Some(s) = screen else {
        return String::new();
    };
    let name = s.title().to_uppercase();
    if automatic {
        return format!("{name} AUTO");
    }
    let all = screens.screens();
    let at = all.iter().position(|x| *x == s).unwrap_or(0);
    // "OWN 1 · 1/3", not "OWN 1 1/3".
    let dot = if matches!(s, NaviScreen::Own(_)) {
        "· "
    } else {
        ""
    };
    format!("{name} {dot}{}/{}", at + 1, all.len())
}

/// The local time where the rider is, with its sign for day, twilight or
/// night: "☼ 14:00". Empty until the sky is known.
pub fn clock(view: &RideView) -> String {
    view.sky
        .as_ref()
        .map(|s| s.sky.hud_clock())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------
// The next turn
// ---------------------------------------------------------------------

/// The banner now: the next turn and its street, else the street ridden; in
/// Unicorn flight the height and the speed.
pub fn turn(view: &RideView, units: Units) -> Banner {
    let imperial = units == Units::Imperial;
    match &view.flight {
        Some(f) => crate::navi_map::flight_banner(f, imperial),
        None => crate::navi_map::make_banner(view, imperial),
    }
}

/// The turn the banner's arrow is drawn for (degrees, + right), in steps of
/// 5: it is drawn again only when it looks different.
pub fn turn_deg(b: &Banner) -> i32 {
    (b.angle_deg.unwrap_or(0.0) / 5.0).round() as i32 * 5
}

// ---------------------------------------------------------------------
// Text in its room
// ---------------------------------------------------------------------

/// Character width of the HUD's font (Fira Mono, em).
pub const EM: f32 = 0.6;

/// How many characters of a font fit into `room`.
pub fn chars_in(room: f32, font: f32) -> usize {
    (room / (font * EM) + 1e-3).floor().max(0.0) as usize
}

/// Cuts `s` to `n` characters (an ellipsis when cut).
pub fn fit(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(n.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Where a field's unit stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitPlace {
    /// Behind the value: "32.4 km/h".
    Value,
    /// Behind the name, where it would make the value small: "Speed km/h".
    Name,
    /// Nowhere: neither has room, and the name says enough (the smallest
    /// phones, as on the slim bar).
    Out,
}

/// The widest values (characters) the unit's place is chosen for: a shorter
/// one counts as this long, so that 9.9 → 10.1 km/h does not move the unit.
pub const PLACE_CHARS: usize = 4;

/// Where the unit stands. `value_font(chars, with_unit)`: the font a value
/// of `chars` characters gets with or without the unit beside it;
/// `name_fits`: the name has room for the unit; below `least` a value beside
/// its unit is too small to read.
pub fn unit_place(
    value: &str,
    unit: &str,
    value_font: impl Fn(usize, bool) -> f32,
    name_fits: bool,
    least: f32,
) -> UnitPlace {
    if unit.is_empty() {
        return UnitPlace::Value;
    }
    let chars = value.chars().count().max(PLACE_CHARS);
    let (beside, alone) = (value_font(chars, true), value_font(chars, false));
    if alone <= beside * 1.2 {
        UnitPlace::Value
    } else if name_fits {
        UnitPlace::Name
    } else if beside < least {
        UnitPlace::Out
    } else {
        UnitPlace::Value
    }
}

/// A field's name as shown, with its unit where that stands there.
pub fn name_text(name: &str, unit: &str, place: UnitPlace) -> String {
    if place == UnitPlace::Name {
        format!("{name} {unit}")
    } else {
        name.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status_line::tests::full_view;

    /// One light per 2 %, up and down, never none on a road, never more
    /// than there are; the colours of the elevation profile.
    #[test]
    fn the_lights_follow_the_gradient() {
        for (grade, lit) in [
            (0.0, 1),
            (0.019, 1),
            (0.021, 2),
            (-0.05, 3),
            (0.098, 5),
            (0.139, 7),
            (0.3, 7),
        ] {
            let l = Lights::at(Some(grade));
            assert_eq!(l.lit, lit, "{grade}");
            let c = band_color(GradeBand::of(grade), false);
            for i in 0..LIGHTS {
                assert_eq!(l.color(i), if i < lit { c } else { LIGHT_OFF });
            }
        }
        let off = Lights::at(None);
        assert!((0..LIGHTS).all(|i| off.color(i) == LIGHT_OFF));
    }

    #[test]
    fn the_title_says_the_screen() {
        let mut s = NaviScreens::default();
        assert_eq!(title(&s, Some(NaviScreen::Ride), false), "RIDE 2/5");
        assert_eq!(title(&s, Some(NaviScreen::Climb), true), "CLIMB AUTO");
        assert_eq!(title(&s, None, false), "");
        s.configure(|c| c.set_screens("climb, own2, ride")).unwrap();
        assert_eq!(title(&s, Some(NaviScreen::Own(2)), false), "OWN 2 · 2/3");
    }

    /// The clock is the time of the place, as the Clock field has it.
    #[test]
    fn the_clock_is_the_place_s_time() {
        let mut v = full_view();
        v.sky = None;
        assert_eq!(clock(&v), "");
        let at = |ms: i64| crate::sky::SkyView {
            sky: ocw_sky::Sky::at(
                ms,
                &ocw_sky::Zone::get("Europe/Vaduz").unwrap(),
                (47.1, 9.5),
                0.0,
            ),
            hud: String::new(),
        };
        // 1 July 2026, 14:00 and 23:30 in Vaduz.
        v.sky = Some(at(1_782_907_200_000));
        assert_eq!(clock(&v), "☼ 14:00");
        let totals = crate::navi_screens::RideTotals::default();
        let from = FieldSource {
            view: &v,
            track: None,
            climb: None,
            totals: &totals,
            units: Units::Metric,
        };
        assert_eq!(from.field(NaviValue::Clock, 190).value, "14:00");
        v.sky = Some(at(1_782_907_200_000 + 34_200_000));
        assert_eq!(clock(&v), "● 23:30");
    }

    /// The unit's place does not change with the value's first digits.
    #[test]
    fn the_unit_keeps_its_place() {
        let font = |chars: usize, unit: bool| {
            let room = if unit { 70.0 } else { 100.0 };
            (room / (chars as f32 * EM)).min(38.0)
        };
        let at = |v: &str, fits| unit_place(v, "km/h", font, fits, 12.0);
        assert_eq!(at("9.9", true), UnitPlace::Name);
        assert_eq!(at("10.1", true), UnitPlace::Name);
        assert_eq!(at("10.1", false), UnitPlace::Value, "29 px is readable");
        let small = |chars: usize, unit: bool| font(chars, unit) * 0.3;
        assert_eq!(
            unit_place("10.1", "km/h", small, false, 12.0),
            UnitPlace::Out
        );
        assert_eq!(unit_place("10.1", "", small, true, 12.0), UnitPlace::Value);
        assert_eq!(name_text("Speed", "km/h", UnitPlace::Name), "Speed km/h");
        assert_eq!(name_text("Speed", "km/h", UnitPlace::Out), "Speed");
    }
}
