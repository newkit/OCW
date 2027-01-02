//! The slim navigation bar on an upright phone (spec 3.2 *The slim bar*):
//! two or three values above the junction picker while the picker has the
//! navi's room.
//!
//! On a phone held upright with the touch chevrons drawn the full navi has
//! no room between the right chevron and the junction picker. While the
//! picker is up this bar stands there instead, with the first values of
//! the navi screen the rider is on ([`bar_values`]); afterwards the full
//! navi comes back, in the picker's place. [`Calm`] keeps the two from
//! taking turns when junctions follow each other closely.
//! [`crate::navi_map`] decides (`fit_device`) and places, this module has
//! the rules and the drawing.

use bevy::prelude::*;

use crate::RideView;
use crate::hud::HudPanel;
use crate::navi_config::{NaviConfig, NaviValue};
use crate::navi_map::{COMPACT_SHARE, GAP_PX, NaviMapInfo, RIGHT_PX, top_limit};
use crate::navi_screens::{FieldSource, NaviField, NaviScreen, NaviShown};

/// The bar's height (UI px): the value over its label.
pub const BAR_H: f32 = 48.0;
/// The most values side by side.
pub const BAR_CELLS: usize = 3;
/// The bar's share of the width with three values. It reaches further to
/// the middle than the navi ([`COMPACT_SHARE`]), so only below
/// [`ROAD_BOTTOM`].
pub const WIDE_SHARE: f32 = 0.42;
/// The road in the middle ends here (share of the UI's height from the
/// top; the phone checks' box).
pub const ROAD_BOTTOM: f32 = 0.75;
/// The narrowest cell with three values (UI px): "Heart rate" in 10 px.
pub const CELL_MIN_W: f32 = 62.0;
const BORDER: f32 = 1.0;
const PAD: f32 = 2.0;
const CELL_GAP: f32 = 3.0;
/// The value's largest font, and the least beside its unit (else the unit
/// is left out: the label says what it is).
pub const VALUE_FONT: f32 = 24.0;
pub const VALUE_WITH_UNIT_MIN: f32 = 18.0;
pub const UNIT_FONT: f32 = 10.0;
pub const LABEL_FONT: f32 = 10.5;

/// Where the bar goes (UI px) and how many values it has room for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarFit {
    pub rect: Rect,
    pub cells: usize,
}

/// Fits the bar between the boxes of `above` (the status line, the right
/// chevron, …) and the junction picker `fan` on a UI area of `window` UI
/// px: right-aligned like the navi, off the road in the middle. `None`: no
/// room (hidden).
pub fn fit_bar(window: Vec2, fan: Rect, above: &[Rect]) -> Option<BarFit> {
    let right = window.x - RIGHT_PX;
    let bottom = fan.min.y - GAP_PX;
    let top = bottom - BAR_H;
    let at = |share: f32, cells: usize| {
        let w = (window.x * share - RIGHT_PX).floor();
        let rect = Rect::new(right - w, top, right, bottom);
        let free = top >= top_limit(above, rect.min.x, right, bottom);
        free.then_some(BarFit { rect, cells })
    };
    let wide = top >= window.y * ROAD_BOTTOM
        && cell_w(window.x * WIDE_SHARE - RIGHT_PX, BAR_CELLS) >= CELL_MIN_W;
    wide.then(|| at(WIDE_SHARE, BAR_CELLS))
        .flatten()
        .or_else(|| at(COMPACT_SHARE, 2))
}

/// A cell's width in a bar `width` wide with `cells` values.
pub fn cell_w(width: f32, cells: usize) -> f32 {
    let n = cells.max(1) as f32;
    ((width - 2.0 * (BORDER + PAD) - CELL_GAP * (n - 1.0)) / n).floor()
}

/// The fonts of a cell `room` wide: the value's, and its unit's where the
/// value stays large beside it. A short value counts as four characters,
/// so 9.9 → 10.1 km/h does not switch the unit.
pub fn cell_fonts(value: &str, unit: &str, room: f32) -> (f32, Option<f32>) {
    let chars = value.chars().count().max(4) as f32;
    let font = |room: f32| ((room / (chars * 0.6)).min(VALUE_FONT) * 2.0).floor() / 2.0;
    let beside = font(room - 3.0 - unit.chars().count() as f32 * UNIT_FONT * 0.6);
    if unit.is_empty() || beside < VALUE_WITH_UNIT_MIN {
        (font(room), None)
    } else {
        (beside, Some(UNIT_FONT))
    }
}

/// The label's font in a cell `room` wide.
pub fn label_font(label: &str, room: f32) -> f32 {
    let chars = label.chars().count().max(1) as f32;
    ((room / (chars * 0.6)).min(LABEL_FONT) * 2.0).floor() / 2.0
}

/// One value of the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarValue {
    /// The distance to the next junction.
    Turn,
    Field(NaviValue),
}

/// What the bar shows for navi screen `screen`, most important first: a
/// field screen's own first fields (a screen of one field is filled up to
/// two); the Climb screen's numbers on a climb (`climbing`); for the
/// screens without fields the way to the turn, the gradient, the power.
pub fn bar_values(screen: NaviScreen, config: &NaviConfig, climbing: bool) -> Vec<BarValue> {
    use BarValue::{Field, Turn};
    use NaviValue as V;
    match screen {
        NaviScreen::Ride | NaviScreen::Totals | NaviScreen::Own(_) => {
            let mut out = config.fields(screen).to_vec();
            for v in [V::Gradient, V::Power] {
                if out.len() < 2 && !out.contains(&v) {
                    out.push(v);
                }
            }
            out.into_iter().map(Field).collect()
        }
        NaviScreen::Climb if climbing => vec![Field(V::Gradient), Field(V::ToTop), Field(V::TopIn)],
        NaviScreen::Map | NaviScreen::Climb | NaviScreen::Status => {
            vec![Turn, Field(V::Gradient), Field(V::Power)]
        }
    }
}

/// The bar's fields with their values now, at most `cells`.
pub fn bar_fields(
    screen: NaviScreen,
    config: &NaviConfig,
    from: &FieldSource,
    cells: usize,
) -> Vec<NaviField> {
    // A bump is no climb, as on the Climb screen.
    let climbing = from.climb.is_some_and(|c| c.gain_m >= 5.0);
    bar_values(screen, config, climbing)
        .into_iter()
        .take(cells)
        .map(|v| match v {
            BarValue::Field(v) => from.field(v, config.max_heart_rate),
            BarValue::Turn if from.view.wild => {
                from.field(NaviValue::Distance, config.max_heart_rate)
            }
            BarValue::Turn => turn_field(from),
        })
        .collect()
}

fn turn_field(from: &FieldSource) -> NaviField {
    let imperial = from.units == crate::hud::Units::Imperial;
    let text = next_junction_m(from.view)
        .map(|m| ocw_map::navi::banner_distance(m.max(0.0), imperial))
        .unwrap_or_else(|| "–".into());
    let (value, unit) = text.split_once(' ').unwrap_or((&text, ""));
    NaviField {
        label: "Next turn",
        value: value.into(),
        unit: unit.into(),
        icon: None,
        turn_deg: None,
    }
}

/// The way to the next junction (m): the picker's, else the one the own
/// path ends at. `None` off the road, in flight and without a road network.
pub fn next_junction_m(view: &RideView) -> Option<f64> {
    if view.wild {
        return None;
    }
    if let Some(j) = &view.junction {
        return Some(j.distance_m);
    }
    let local = view.local()?;
    if view.flight.is_some() || view.off_road.contains_key(&local.id) {
        return None;
    }
    let (_, at) = view.paths.get(&local.id)?.next_junction()?;
    Some(at - local.state.distance)
}

/// How long until the picker shows again at this speed (s).
pub fn picker_in_s(view: &RideView) -> Option<f64> {
    let speed = view.local()?.state.speed.abs();
    let way = next_junction_m(view)? - crate::junction::lookahead_m(speed);
    Some(way.max(0.0) / speed.max(2.0))
}

/// After the picker went, the bar stays this long (s): one that comes back
/// at once changes nothing.
pub const HOLD_S: f64 = 1.5;
/// The full navi comes back only if it can stay this long (s) before the
/// next junction's picker takes its room again.
pub const FULL_MIN_S: f64 = 6.0;

/// Whether the bar stands in for the navi: with the picker at once, after
/// it until [`HOLD_S`] have passed and the full navi can stay for
/// [`FULL_MIN_S`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Calm {
    bar: bool,
    clear_s: f64,
}

impl Calm {
    /// One frame of `dt` s: `picker`, the junction picker is up;
    /// `picker_in`, the time until it is again (asked only when it
    /// matters).
    pub fn step(&mut self, picker: bool, picker_in: impl FnOnce() -> Option<f64>, dt: f64) -> bool {
        if picker {
            *self = Self {
                bar: true,
                clear_s: 0.0,
            };
        } else if self.bar {
            self.clear_s += dt;
            if self.clear_s >= HOLD_S && picker_in().is_none_or(|s| s >= FULL_MIN_S) {
                self.bar = false;
            }
        }
        self.bar
    }
}

// ---------------------------------------------------------------------
// Bevy
// ---------------------------------------------------------------------

/// The bar's box.
#[derive(Component)]
pub struct Bar;
#[derive(Component, Clone, Copy)]
pub struct BarCell(usize);
#[derive(Component, Clone, Copy)]
pub struct BarLabel(pub usize);
#[derive(Component, Clone, Copy)]
pub struct BarNumber(usize);
#[derive(Component, Clone, Copy)]
pub struct BarUnit(usize);

/// Nearly opaque with a light edge: the same white on dark over snow and at
/// night.
const BAR_BG: Color = Color::srgba(0.06, 0.07, 0.08, 0.92);
const BAR_EDGE: Color = Color::srgb(0.35, 0.38, 0.41);
const LABEL: Color = Color::srgb(0.78, 0.82, 0.85);

/// Spawns the bar (hidden until the navi has no room).
pub fn spawn(mut commands: Commands) {
    let text = |c: Color| {
        (
            Text::new(""),
            TextFont::default(),
            TextColor(c),
            TextLayout::no_wrap(),
        )
    };
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                height: px(BAR_H),
                padding: UiRect::all(px(PAD)),
                border: UiRect::all(px(BORDER)),
                border_radius: BorderRadius::all(px(9)),
                column_gap: px(CELL_GAP),
                display: Display::None,
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(BAR_BG),
            BorderColor::all(BAR_EDGE),
            // Over the touch zones' marks at the edge.
            ZIndex(1),
            Bar,
            HudPanel,
            Pickable::IGNORE,
        ))
        .with_children(|b| {
            for i in 0..BAR_CELLS {
                b.spawn((
                    Node {
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        display: Display::None,
                        ..default()
                    },
                    BarCell(i),
                ))
                .with_children(|c| {
                    c.spawn(Node {
                        align_items: AlignItems::Baseline,
                        column_gap: px(3),
                        ..default()
                    })
                    .with_children(|v| {
                        v.spawn((text(Color::WHITE), BarNumber(i)));
                        v.spawn((text(LABEL), BarUnit(i)));
                    });
                    c.spawn((text(LABEL), BarLabel(i)));
                });
            }
        });
}

/// Places the bar and fills its cells ([`NaviMapInfo::bar`],
/// [`NaviShown::bar`]).
#[allow(clippy::type_complexity)] // a Bevy system: disjoint UI queries
pub fn draw(
    info: Res<NaviMapInfo>,
    shown: Res<NaviShown>,
    mut bar: Query<&mut Node, (With<Bar>, Without<BarCell>)>,
    mut cells: Query<(&BarCell, &mut Node), Without<Bar>>,
    mut texts: ParamSet<(
        Query<(&BarNumber, &mut Text, &mut TextFont)>,
        Query<(&BarUnit, &mut Text, &mut TextFont)>,
        Query<(&BarLabel, &mut Text, &mut TextFont)>,
    )>,
) {
    let Ok(mut node) = bar.single_mut() else {
        return;
    };
    let fields = &shown.bar;
    let fit = info.bar.map(|b| b.fit).filter(|_| !fields.is_empty());
    let mut want = node.clone();
    want.display = Display::None;
    if let Some(f) = fit {
        want.display = Display::Flex;
        want.left = px(f.rect.min.x);
        want.top = px(f.rect.min.y);
        want.width = px(f.rect.width());
    }
    if *node != want {
        *node = want;
    }
    let Some(f) = fit else { return };
    let w = cell_w(f.rect.width(), fields.len());
    // A hair of air at each side.
    let room = w - 2.0;
    for (c, mut n) in &mut cells {
        let display = if c.0 < fields.len() {
            Display::Flex
        } else {
            Display::None
        };
        if n.display != display || n.width != px(w) {
            n.display = display;
            n.width = px(w);
        }
    }
    let set = |t: &mut Mut<Text>, font: &mut Mut<TextFont>, s: &str, size: f32| {
        if t.0 != s {
            t.0 = s.to_string();
        }
        if !matches!(font.font_size, FontSize::Px(p) if (p - size).abs() < 0.1) {
            font.font_size = size.into();
        }
    };
    let fonts = |f: &NaviField| cell_fonts(&f.value, &f.unit, room);
    for (i, mut t, mut font) in &mut texts.p0() {
        if let Some(f) = fields.get(i.0) {
            set(&mut t, &mut font, &f.value, fonts(f).0);
        }
    }
    for (i, mut t, mut font) in &mut texts.p1() {
        if let Some(f) = fields.get(i.0) {
            match fonts(f).1 {
                Some(size) => set(&mut t, &mut font, &f.unit, size),
                None => set(&mut t, &mut font, "", UNIT_FONT),
            }
        }
    }
    for (i, mut t, mut font) in &mut texts.p2() {
        if let Some(f) = fields.get(i.0) {
            set(&mut t, &mut font, f.label, label_font(f.label, room));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hud_fit::HudLayout;
    use crate::navi_map::{fan_rect, fit_map_compact};
    use crate::touch_hud::{chevron_rects, corner_buttons};

    /// Upright phones: (CSS px of the page, the insets top and bottom).
    const PHONES: [(f32, f32, f32, f32); 12] = [
        (320.0, 568.0, 0.0, 0.0),
        (360.0, 560.0, 0.0, 0.0),
        (360.0, 640.0, 0.0, 0.0),
        (360.0, 640.0, 24.0, 24.0),
        (360.0, 740.0, 0.0, 0.0),
        (375.0, 667.0, 0.0, 0.0),
        (390.0, 844.0, 47.0, 34.0),
        (393.0, 852.0, 59.0, 34.0),
        (412.0, 915.0, 0.0, 0.0),
        (412.0, 760.0, 0.0, 0.0),
        (430.0, 932.0, 59.0, 34.0),
        (430.0, 932.0, 0.0, 0.0),
    ];

    struct Phone {
        ui: Vec2,
        fan: Rect,
        profile: Rect,
        /// The status line, the chevrons and the corner buttons.
        above: Vec<Rect>,
    }

    fn phone((w, h, top, bottom): (f32, f32, f32, f32), left_handed: bool) -> Phone {
        let l = HudLayout::of(Vec2::new(w, h - top - bottom), 1.0);
        assert!(l.narrow, "{w}×{h}");
        let ui = l.ui_px;
        let status = Rect::new(12.0, 12.0, ui.x - 12.0, 12.0 + 90.0);
        let size = crate::hud::profile_size(ui, true);
        let profile = Rect::new(
            12.0,
            ui.y - 12.0 - size.y - 48.0,
            28.0 + size.x,
            ui.y - 12.0,
        );
        let mut above = vec![status];
        above.extend(chevron_rects(ui));
        above.extend(corner_buttons(ui, l.fit, &[status], left_handed).map(|(_, r)| r));
        Phone {
            ui,
            fan: fan_rect(ui, Some(profile)),
            profile,
            above,
        }
    }

    /// Where the navi has no room beside the picker the bar has: clear of
    /// the picker, the status line, the chevrons, the buttons and the
    /// profile, inside the safe area, off the road in the middle, with two
    /// or three values; and with the picker gone the full navi fits.
    #[test]
    fn the_bar_fits_every_upright_phone_beside_the_rest() {
        let mut seen = Vec::new();
        for size in PHONES {
            for left_handed in [false, true] {
                let p = phone(size, left_handed);
                if fit_map_compact(p.ui, p.fan, Some(p.profile), &p.above).is_some() {
                    continue;
                }
                let b = fit_bar(p.ui, p.fan, &p.above).unwrap_or_else(|| panic!("{size:?}"));
                let r = b.rect;
                let road = Rect::new(
                    p.ui.x * 0.35,
                    p.ui.y * 0.4,
                    p.ui.x * 0.65,
                    p.ui.y * ROAD_BOTTOM,
                );
                for o in p.above.iter().chain([&p.fan, &p.profile, &road]) {
                    assert!(r.intersect(*o).is_empty(), "{size:?}: {r:?} on {o:?}");
                }
                assert!(r.min.x >= 0.0 && r.max.x <= p.ui.x && r.max.y <= p.ui.y);
                assert!(cell_w(r.width(), b.cells) >= 60.0, "{size:?}: {b:?}");
                // The picker gone: the full navi, clear of the rest.
                let full = fit_map_compact(
                    p.ui,
                    Rect::from_corners(p.ui, p.ui),
                    Some(p.profile),
                    &p.above,
                )
                .unwrap_or_else(|| panic!("{size:?}: the full navi"));
                for o in p.above.iter().chain([&p.profile]) {
                    assert!(full.rect.intersect(*o).is_empty(), "{size:?}");
                }
                seen.push((size.0, size.1, size.2, b.cells));
            }
        }
        // The phones of the task: a large one with a notch, a small one.
        assert!(seen.contains(&(430.0, 932.0, 59.0, 3)), "{seen:?}");
        assert!(seen.contains(&(360.0, 640.0, 0.0, 2)), "{seen:?}");
        // No room at all: hidden rather than over something.
        let p = phone(PHONES[2], false);
        let low = Rect::new(0.0, 0.0, p.ui.x, p.fan.min.y - 20.0);
        assert_eq!(fit_bar(p.ui, p.fan, &[low]), None);
    }

    /// Every value the rider can choose stays readable in the narrowest
    /// cell and fits it; the unit does not come and go as a value gets a
    /// digit more.
    #[test]
    fn every_value_is_readable_in_the_bar() {
        let room = 60.0 - 2.0;
        let long = [
            ("99.9", "km/h"),
            ("1250", "W"),
            ("120", "rpm"),
            ("1:12:05", ""),
            ("-12.5", "%"),
            ("123.4", "km"),
            ("2450", "ft"),
            ("250", "m"),
            ("calm", ""),
        ];
        for (v, u) in long {
            let (font, unit) = cell_fonts(v, u, room);
            assert!(font >= 13.5, "{v} {u}: {font}");
            let unit_w = unit.map_or(0.0, |f| 3.0 + u.len() as f32 * f * 0.6);
            assert!(v.chars().count() as f32 * font * 0.6 + unit_w <= room + 0.1);
        }
        for v in NaviValue::ALL {
            assert!(label_font(v.label(), room) >= 9.5, "{}", v.label());
        }
        assert!(label_font("Next turn", room) >= 9.5);
        for (a, b, u) in [
            ("9.9", "10.1", "km/h"),
            ("99", "101", "rpm"),
            ("90", "110", "W"),
        ] {
            let shown = |v| cell_fonts(v, u, room).1.is_some();
            assert_eq!(shown(a), shown(b), "{a} → {b} {u}");
        }
        // The height holds the value over its label.
        const { assert!((VALUE_FONT + LABEL_FONT) * 1.2 <= BAR_H - 2.0 * (BORDER + PAD)) };
    }

    #[test]
    fn the_bar_shows_the_first_values_of_the_screen() {
        use BarValue::{Field, Turn};
        use NaviValue as V;
        let mut c = NaviConfig::default();
        let first = |s, c: &NaviConfig| bar_values(s, c, false)[..2].to_vec();
        assert_eq!(
            first(NaviScreen::Ride, &c),
            [Field(V::Speed), Field(V::Power)]
        );
        c.set_fields(NaviScreen::Ride, "heart_rate,cadence,speed,power")
            .unwrap();
        assert_eq!(
            first(NaviScreen::Ride, &c),
            [Field(V::HeartRate), Field(V::Cadence)]
        );
        // One field: filled up to two, without a value twice.
        c.set_fields(NaviScreen::Own(1), "clock").unwrap();
        assert_eq!(
            bar_values(NaviScreen::Own(1), &c, false),
            [Field(V::Clock), Field(V::Gradient)]
        );
        c.set_fields(NaviScreen::Own(1), "gradient").unwrap();
        assert_eq!(
            bar_values(NaviScreen::Own(1), &c, false),
            [Field(V::Gradient), Field(V::Power)]
        );
        let without_fields = [Turn, Field(V::Gradient), Field(V::Power)];
        for s in [NaviScreen::Map, NaviScreen::Status, NaviScreen::Climb] {
            assert_eq!(bar_values(s, &c, false), without_fields, "{s:?}");
        }
        assert_eq!(
            bar_values(NaviScreen::Climb, &c, true),
            [Field(V::Gradient), Field(V::ToTop), Field(V::TopIn)]
        );
    }

    /// The bar comes with the picker at once and goes when the picker is
    /// away for good: not in a short gap, not before a junction close by.
    #[test]
    fn the_bar_stays_between_close_junctions() {
        let dt = 0.1;
        let mut c = Calm::default();
        assert!(!c.step(false, || Some(0.5), dt), "the navi stays until it");
        assert!(c.step(true, || None, dt), "at once");
        for _ in 0..14 {
            assert!(c.step(false, || None, dt), "a short gap");
        }
        assert!(c.step(true, || None, dt));
        for _ in 0..200 {
            assert!(c.step(false, || Some(FULL_MIN_S - 1.0), dt), "one close by");
        }
        assert!(!c.step(false, || Some(FULL_MIN_S + 1.0), dt));
        // Back on the full navi a junction coming closer changes nothing
        // until its picker is up.
        assert!(!c.step(false, || Some(0.1), dt));
        assert!(c.step(true, || None, dt));
    }
}
