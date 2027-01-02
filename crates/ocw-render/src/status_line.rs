//! The HUD's status line at the top (spec 3.2 *The status line*, stage H1
//! of the HUD and navi rework, decided in chat 2026-12-21): one row of
//! fields, each a small drawn icon ([`crate::hud_icons`]) and a number, in
//! a fixed order –
//!
//! ```text
//! 32.4 km/h  245 W │ ⛰ 7.3 %  ⟳ 88 rpm  ♥ 142  ⏱ 1:12:05 │ ↑ 812 m  ↔ 48.3 km  ⚑ 31.7 km │ 🛣 Route de l'Envalira │ rider bike │ ☀ 4 °C  ↓ 12 km/h
//! ```
//!
//! - speed and power as big numbers (no icon);
//! - the gradient at the rider, the cadence, the heart rate (the beating
//!   heart of [`crate::heart_hud`]) and the ride time (time ridden, not
//!   the clock);
//! - climbed, the distance ridden and – only with a route that has an end
//!   or a lap – the distance to go;
//! - the road's name with a road in front;
//! - the rider's and the bike's condition as two icons, only while damage
//!   is on: white when fine, then yellow, orange, red, each with the
//!   status's mark inside (never colour alone), flashing on a hit;
//! - the weather (sun, moon, cloud, rain, snow, fog, thunder) with the
//!   temperature, and the wind's arrow relative to the rider's heading
//!   (a headwind points down, at the rider) with its speed.
//!
//! **Mobile** (the compact HUD, a phone): row 1 the weather, the wind,
//! the speed and the power (and the damage icons where they fit); row 2
//! the road name, then the compact fields (gradient, cadence, heart rate,
//! time). What does not fit the width is left out as a whole, always in the
//! same order ([`LEAVE_1`], row 2 from its end); the navi's screens show
//! it (stage H2). Each is one line, never two. Climbed and the distances
//! are on the navi on a phone.
//!
//! The model is pure ([`status_line`], [`rows`]); the Bevy part fills a
//! fixed set of slots per row.

use bevy::prelude::*;
use ocw_core::mps_to_kmh;
use ocw_sim::damage::Status;
use ocw_weather::{Condition, RelativeWind};

use crate::RideView;
use crate::hud::Units;
use crate::hud_icons::{HudIcons, ICON, Icon};

/// A field of the status line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    Speed,
    Power,
    Grade,
    Cadence,
    Heart,
    Time,
    Climbed,
    Distance,
    ToGo,
    Road,
    Damage,
    Weather,
    Wind,
}

impl Field {
    /// The desktop's order.
    pub const DESKTOP: [Field; 13] = [
        Field::Speed,
        Field::Power,
        Field::Grade,
        Field::Cadence,
        Field::Heart,
        Field::Time,
        Field::Climbed,
        Field::Distance,
        Field::ToGo,
        Field::Road,
        Field::Damage,
        Field::Weather,
        Field::Wind,
    ];
    /// The phone's first row …
    pub const MOBILE_1: [Field; 5] = [
        Field::Weather,
        Field::Wind,
        Field::Speed,
        Field::Power,
        Field::Damage,
    ];
    /// … and its second (the fields drop out from the end when they do
    /// not fit; the damage icons come here when row 1 is full).
    pub const MOBILE_2: [Field; 6] = [
        Field::Damage,
        Field::Road,
        Field::Grade,
        Field::Cadence,
        Field::Heart,
        Field::Time,
    ];

    /// The group: a thin line stands between groups.
    pub fn group(self) -> u8 {
        match self {
            Field::Speed | Field::Power => 0,
            Field::Grade | Field::Cadence | Field::Heart | Field::Time => 1,
            Field::Climbed | Field::Distance | Field::ToGo => 2,
            Field::Road => 3,
            Field::Damage => 4,
            Field::Weather | Field::Wind => 5,
        }
    }

    /// Shown as a big number.
    pub fn big(self) -> bool {
        matches!(self, Field::Speed | Field::Power)
    }

    /// The field's fixed icon (the weather's follows the weather, the
    /// heart is the beating heart, the damage has its own two).
    pub fn icon(self) -> Option<Icon> {
        match self {
            Field::Grade => Some(Icon::Grade),
            Field::Cadence => Some(Icon::Cadence),
            Field::Time => Some(Icon::Time),
            Field::Climbed => Some(Icon::Climbed),
            Field::Distance => Some(Icon::Distance),
            Field::ToGo => Some(Icon::ToGo),
            Field::Road => Some(Icon::Road),
            Field::Wind => Some(Icon::Wind),
            _ => None,
        }
    }
}

/// One field's text: the number and its unit (small).
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub field: Field,
    pub value: String,
    pub unit: String,
}

/// The two damage icons' states.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DamageIcons {
    pub rider: Status,
    pub bike: Status,
    /// The flash after a hit (0–1).
    pub rider_flash: f32,
    pub bike_flash: f32,
}

/// The whole line.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StatusLine {
    /// The fields that show, in the desktop's order.
    pub items: Vec<Item>,
    pub damage: Option<DamageIcons>,
    /// The weather's icon.
    pub weather: Option<Icon>,
    /// The wind arrow's direction on screen (degrees clockwise from up =
    /// ahead; 180: a headwind, pointing at the rider); `None`: calm.
    pub wind_deg: Option<f32>,
}

impl StatusLine {
    pub fn get(&self, f: Field) -> Option<&Item> {
        self.items.iter().find(|i| i.field == f)
    }

    pub fn has(&self, f: Field) -> bool {
        self.get(f).is_some()
    }

    pub fn fields(&self) -> Vec<Field> {
        self.items.iter().map(|i| i.field).collect()
    }

    /// The line as text (for the layout hook and the tests): the fields
    /// with a name for each icon, groups apart by " | ".
    pub fn text(&self, fields: &[Field]) -> String {
        let mut out = String::new();
        let mut last: Option<u8> = None;
        for f in fields {
            let Some(i) = self.get(*f) else { continue };
            if let Some(g) = last {
                out.push_str(if g == f.group() { "  " } else { " | " });
            }
            last = Some(f.group());
            let name = match f {
                Field::Damage => {
                    let d = self.damage.expect("damage icons with the field");
                    format!(
                        "rider {} bike {}",
                        status_word(d.rider),
                        status_word(d.bike)
                    )
                }
                Field::Weather => format!("{:?}", self.weather.unwrap_or(Icon::Sun)).to_lowercase(),
                Field::Wind => match self.wind_deg {
                    Some(d) => format!("wind {d:.0}°"),
                    None => "wind".into(),
                },
                Field::Heart => "heart".into(),
                other => other
                    .icon()
                    .map(|i| format!("{i:?}").to_lowercase())
                    .unwrap_or_default(),
            };
            let body = [i.value.as_str(), i.unit.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            if name.is_empty() {
                out.push_str(&body);
            } else if body.is_empty() {
                out.push_str(&name);
            } else {
                out.push_str(&format!("{name} {body}"));
            }
        }
        out
    }
}

/// "fine" / "warning" / …: the damage icons' state in words.
pub fn status_word(s: Status) -> &'static str {
    match s {
        Status::Good => "fine",
        Status::Warning => "warning",
        Status::Serious => "serious",
        Status::Critical => "critical",
    }
}

/// The damage icons' colour: white when fine, then yellow, orange, red.
pub fn damage_rgb(s: Status) -> [f32; 3] {
    match s {
        Status::Good => [0.96, 0.96, 0.96],
        Status::Warning => [0.99, 0.86, 0.22],
        Status::Serious => [0.98, 0.55, 0.14],
        Status::Critical => [0.93, 0.22, 0.20],
    }
}

/// The mark inside a damage icon (none while fine; the status's sign).
pub fn damage_mark(s: Status) -> &'static str {
    match s {
        Status::Good => "",
        other => other.icon(),
    }
}

/// Where the wind arrow points on screen (degrees clockwise from up, up =
/// the rider's heading): where the air goes, so a headwind points down at
/// the rider and a tailwind up; `None` below 1 km/h (calm).
pub fn wind_arrow_deg(w: &RelativeWind) -> Option<f32> {
    if w.speed() * 3.6 < 1.0 {
        return None;
    }
    Some(((w.from_deg() + 180.0).rem_euclid(360.0)) as f32)
}

/// The weather's icon (the moon instead of the sun at night).
pub fn weather_icon(c: Condition, night: bool) -> Icon {
    match c {
        Condition::Clear if night => Icon::Moon,
        Condition::Clear => Icon::Sun,
        Condition::Fair if night => Icon::FairNight,
        Condition::Fair => Icon::Fair,
        Condition::Cloudy | Condition::Overcast => Icon::Cloud,
        Condition::Fog => Icon::Fog,
        Condition::Drizzle | Condition::Rain | Condition::HeavyRain => Icon::Rain,
        Condition::Thunderstorm => Icon::Thunder,
        Condition::Snow | Condition::HeavySnow | Condition::Sleet | Condition::Hail => Icon::Snow,
    }
}

/// Road names longer than this are cut with an ellipsis (desktop, phone).
pub const ROAD_CHARS: usize = 22;
pub const ROAD_CHARS_MOBILE: usize = 16;

fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n.saturating_sub(1)).collect();
        t = t.trim_end().to_string();
        t.push('…');
        t
    }
}

fn format_time(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

/// The status line of the local rider (`None`: no own rider yet, or in
/// flight – the flight panel shows then). `mobile`: the phone's shorter
/// texts (the road name, the wind without its unit).
pub fn status_line(view: &RideView, units: Units, mobile: bool) -> Option<StatusLine> {
    if view.flight.is_some() {
        return None;
    }
    let local = view.local()?;
    let item = |field: Field, value: String, unit: &str| Item {
        field,
        value,
        unit: unit.to_string(),
    };
    let mut items = Vec::new();
    let (speed, unit) = units.speed(mps_to_kmh(local.state.speed.abs()));
    items.push(item(Field::Speed, format!("{speed:.1}"), unit));
    // The power with the keys' part on a trainer and the reverse.
    let mut power_unit = "W".to_string();
    if view.key_power_w.abs() > 0.5 {
        power_unit.push_str(&format!(" {:+.0} keys", view.key_power_w));
    }
    if local.power_w <= -0.5 {
        power_unit.push_str(" REVERSE");
    }
    items.push(item(
        Field::Power,
        ocw_core::rounded(local.power_w, 0),
        &power_unit,
    ));
    let track = view.track(local.id);
    let g = track.sample(local.state.distance).grade * 100.0;
    items.push(item(Field::Grade, ocw_core::rounded(g, 1), "%"));
    items.push(item(
        Field::Cadence,
        local
            .cadence_rpm
            .map_or_else(|| "-".into(), |c| format!("{c:.0}")),
        "rpm",
    ));
    if let Some(h) = local.heart_rate_bpm {
        items.push(item(Field::Heart, format!("{h:.0}"), ""));
    }
    items.push(item(Field::Time, format_time(view.elapsed_s), ""));
    if let Some(c) = view.climbing_m {
        let (up, u) = units.height(c.max(0.0));
        items.push(item(Field::Climbed, format!("{up:.0}"), u));
    }
    let (d, du) = units.distance(local.state.distance.max(0.0));
    items.push(item(Field::Distance, format!("{d:.1}"), du));
    if !view.wild
        && let Some(m) = view.route_to_go_m
    {
        let (d, du) = units.distance(m.max(0.0));
        items.push(item(Field::ToGo, format!("{d:.1}"), du));
    }
    // A fixed course calls the road by the route's name. Wild has no
    // such label, even on a world that has only that one road.
    let road = if view.wild {
        "Wild mode".into()
    } else {
        track.name_at(local.state.distance)
    };
    if !road.trim().is_empty() {
        let n = if mobile {
            ROAD_CHARS_MOBILE
        } else {
            ROAD_CHARS
        };
        items.push(item(Field::Road, cut(road.trim(), n), ""));
    }
    let damage = view.damage.as_ref().map(|d| DamageIcons {
        rider: d.rider.status,
        bike: d.bike.status,
        rider_flash: d.rider.flash,
        bike_flash: d.bike.flash,
    });
    if damage.is_some() {
        items.push(item(Field::Damage, String::new(), ""));
    }
    let mut weather = None;
    let mut wind_deg = None;
    if let Some(w) = &view.weather {
        let night = view
            .sky
            .as_ref()
            .is_some_and(|s| s.sky.sun.elevation_deg < -0.833);
        weather = Some(weather_icon(w.state.condition(), night));
        items.push(item(
            Field::Weather,
            ocw_core::rounded(w.state.temperature_c, 0),
            "°C",
        ));
        if let Some(rw) = &w.rider_wind {
            wind_deg = wind_arrow_deg(rw);
            let (s, u) = units.speed(rw.speed() * 3.6);
            let value = if wind_deg.is_some() {
                format!("{s:.0}")
            } else {
                "calm".into()
            };
            let unit = if mobile || wind_deg.is_none() { "" } else { u };
            items.push(item(Field::Wind, value, unit));
        }
    }
    Some(StatusLine {
        items,
        damage,
        weather,
        wind_deg,
    })
}

/// The measures of the line (UI px; the HUD font is monospaced, a
/// character 0.6 of its size wide).
pub const BIG_FONT: f32 = 28.0;
pub const VALUE_FONT: f32 = 20.0;
pub const UNIT_FONT: f32 = 14.0;
/// Between fields, and the group line's width with its margins.
pub const FIELD_GAP: f32 = 10.0;
pub const SEP_W: f32 = 1.0 + 2.0 * 5.0;
/// Between an icon and its number.
pub const ICON_GAP: f32 = 4.0;
/// The damage icons' height and the heart's box.
pub const DAMAGE_H: f32 = 22.0;
/// A row's height (the big font's line).
pub const ROW_H: f32 = BIG_FONT * 1.2;
/// Between the rows.
pub const ROW_GAP: f32 = 2.0;

fn chars(s: &str) -> f32 {
    s.chars().count() as f32
}

/// A field's width (UI px, without the gap and the group line).
pub fn item_width(line: &StatusLine, item: &Item) -> f32 {
    if item.field == Field::Damage {
        let k = DAMAGE_H / crate::damage_icon::RIDER_ICON.y;
        return (crate::damage_icon::RIDER_ICON.x + crate::damage_icon::BIKE_ICON.x) * k + 4.0;
    }
    let font = if item.field.big() {
        BIG_FONT
    } else {
        VALUE_FONT
    };
    let icon = match item.field {
        Field::Heart => crate::heart_hud::BOX.x,
        Field::Weather => ICON + ICON_GAP,
        Field::Wind if line.wind_deg.is_none() => 0.0,
        f if f.icon().is_some() => ICON + ICON_GAP,
        _ => 0.0,
    };
    let unit = if item.unit.is_empty() {
        0.0
    } else {
        (chars(&item.unit) + 1.0) * UNIT_FONT * 0.6
    };
    icon + chars(&item.value) * font * 0.6 + unit
}

/// What leaves the phone's first row, in this order, while it is too wide
/// (a large HUD, the power with the keys' part): the damage icons (they go
/// to the second row), the wind, the weather. The speed and the power stay.
pub const LEAVE_1: [Field; 3] = [Field::Damage, Field::Wind, Field::Weather];

/// The fields of each row (desktop: one row in its order, which wraps in
/// a narrow panel – [`wrapped`]; phone: two rows, each one line: what does
/// not fit `inner` UI px left out in a fixed order).
pub fn rows(line: &StatusLine, mobile: bool, inner: f32) -> Vec<Vec<Field>> {
    if !mobile {
        return vec![
            Field::DESKTOP
                .into_iter()
                .filter(|f| line.has(*f))
                .collect(),
        ];
    }
    let width = |fs: &[Field]| row_width(line, fs);
    let mut one: Vec<Field> = Field::MOBILE_1
        .into_iter()
        .filter(|f| line.has(*f))
        .collect();
    for leaves in LEAVE_1 {
        if width(&one) <= inner {
            break;
        }
        one.retain(|f| *f != leaves);
    }
    let damage_low = line.has(Field::Damage) && !one.contains(&Field::Damage);
    let mut two: Vec<Field> = Field::MOBILE_2
        .into_iter()
        .filter(|f| line.has(*f) && (*f != Field::Damage || damage_low))
        .collect();
    // From the end: the time first, the road's name last.
    while !two.is_empty() && width(&two) > inner {
        two.pop();
    }
    vec![one, two]
}

/// A row's width (UI px) in one line: the fields, their gaps and the
/// group lines.
pub fn row_width(line: &StatusLine, fields: &[Field]) -> f32 {
    let seps = separators(fields);
    fields
        .iter()
        .zip(seps)
        .filter_map(|(f, s)| {
            line.get(*f)
                .map(|i| item_width(line, i) + if s { SEP_W } else { 0.0 })
        })
        .sum::<f32>()
        + FIELD_GAP * fields.len().saturating_sub(1) as f32
}

/// Whether a group line stands before each field: before the first field
/// of a group, not at the row's start.
pub fn separators(fields: &[Field]) -> Vec<bool> {
    fields
        .iter()
        .enumerate()
        .map(|(i, f)| i > 0 && fields[i - 1].group() != f.group())
        .collect()
}

/// The lines a row takes when it wraps at `inner` UI px (flex wrap: a
/// field moves to the next line when it does not fit).
pub fn wrapped(line: &StatusLine, fields: &[Field], inner: f32) -> usize {
    let seps = separators(fields);
    let mut lines = 0;
    let mut x = 0.0f32;
    for (f, s) in fields.iter().zip(seps) {
        let Some(i) = line.get(*f) else { continue };
        let w = item_width(line, i) + if s { SEP_W } else { 0.0 };
        if lines == 0 {
            lines = 1;
            x = w;
        } else if x + FIELD_GAP + w > inner {
            lines += 1;
            x = w;
        } else {
            x += FIELD_GAP + w;
        }
    }
    lines
}

/// How a row is laid out: one that fits must not wrap. The panel is as
/// wide as its widest row, and rounded to whole pixels that can be a
/// fraction too narrow for that very row: its last field (the ride's time
/// on an upright phone) went to a line the panel's height did not count,
/// and pushed the weather's credit over the panel's lower edge.
pub fn row_wrap(line: &StatusLine, fields: &[Field], inner: f32) -> FlexWrap {
    if row_width(line, fields) <= inner {
        FlexWrap::NoWrap
    } else {
        FlexWrap::Wrap
    }
}

/// The rows' height (UI px) at `inner` UI px.
pub fn rows_height(line: &StatusLine, rows: &[Vec<Field>], inner: f32) -> f32 {
    let lines: usize = rows
        .iter()
        .map(|r| wrapped(line, r, inner))
        .sum::<usize>()
        .max(1);
    lines as f32 * ROW_H + (lines - 1) as f32 * ROW_GAP
}

// --- Bevy ---------------------------------------------------------------

/// The rows' container in the bike computer's panel.
#[derive(Component)]
pub struct StatusRoot;

/// A row: 0 the desktop's, 1 and 2 the phone's.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusRow(pub u8);

/// A field's slot in a row.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    pub row: u8,
    pub field: Field,
}

/// The slot's group line, icon, number and unit.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotSep(pub Slot);
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotIcon(pub Slot);
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotValue(pub Slot);
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotUnit(pub Slot);
/// A damage icon (rider: `true`), its background (the flash) and its mark.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DamageIcon(pub u8, pub bool);
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DamageMark(pub u8, pub bool);

/// What the line shows now (for the layout hook and the tests).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct HudStatus {
    pub line: Option<StatusLine>,
    /// The fields of each shown row.
    pub rows: Vec<Vec<Field>>,
    /// The rows as text, one per line.
    pub text: String,
}

const ROW_FIELDS: [&[Field]; 3] = [&Field::DESKTOP, &Field::MOBILE_1, &Field::MOBILE_2];

fn spawn_slot(row: &mut ChildSpawnerCommands, slot: Slot) {
    let big = slot.field.big();
    row.spawn((
        Node {
            display: Display::None,
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: px(ICON_GAP),
            flex_shrink: 0.0,
            ..default()
        },
        slot,
    ))
    .with_children(|s| {
        // The group line before the field.
        s.spawn((
            Node {
                display: Display::None,
                width: px(1),
                height: px(20),
                margin: UiRect::right(px(5)),
                ..default()
            },
            BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.35)),
            SlotSep(slot),
        ));
        match slot.field {
            Field::Damage => {
                for rider in [true, false] {
                    let size = if rider {
                        crate::damage_icon::RIDER_ICON
                    } else {
                        crate::damage_icon::BIKE_ICON
                    } * (DAMAGE_H / crate::damage_icon::RIDER_ICON.y);
                    s.spawn((
                        Node {
                            width: px(size.x),
                            height: px(size.y),
                            flex_shrink: 0.0,
                            border_radius: BorderRadius::all(px(3)),
                            ..default()
                        },
                        BackgroundColor(Color::NONE),
                        ImageNode::default(),
                        DamageIcon(slot.row, rider),
                    ))
                    .with_child((
                        Node {
                            position_type: PositionType::Absolute,
                            right: px(-2),
                            bottom: px(-3),
                            ..default()
                        },
                        Text::new(""),
                        TextFont {
                            font_size: 11.0.into(),
                            ..default()
                        },
                        TextColor(Color::WHITE),
                        TextShadow::default(),
                        DamageMark(slot.row, rider),
                    ));
                }
                return;
            }
            Field::Heart => {}
            _ => {
                s.spawn((
                    Node {
                        display: Display::None,
                        width: px(ICON),
                        height: px(ICON),
                        flex_shrink: 0.0,
                        ..default()
                    },
                    ImageNode::default(),
                    UiTransform::default(),
                    SlotIcon(slot),
                ));
            }
        }
        s.spawn((
            Text::new(""),
            TextFont {
                font_size: (if big { BIG_FONT } else { VALUE_FONT }).into(),
                ..default()
            },
            TextLayout::no_wrap(),
        ))
        .with_children(|t| {
            if slot.field == Field::Heart {
                t.spawn(crate::heart_hud::inline_heart());
            }
            t.spawn((
                TextSpan::new(""),
                TextFont {
                    font_size: (if big { BIG_FONT } else { VALUE_FONT }).into(),
                    ..default()
                },
                TextColor(Color::WHITE),
                SlotValue(slot),
            ));
            t.spawn((
                TextSpan::new(""),
                TextFont {
                    font_size: UNIT_FONT.into(),
                    ..default()
                },
                TextColor(Color::srgb(0.8, 0.8, 0.8)),
                SlotUnit(slot),
            ));
        });
    });
}

/// Spawns the rows (hidden until there is a line) under `parent`.
pub fn spawn(parent: &mut ChildSpawnerCommands) {
    parent
        .spawn((
            Node {
                display: Display::None,
                flex_direction: FlexDirection::Column,
                row_gap: px(ROW_GAP),
                ..default()
            },
            StatusRoot,
        ))
        .with_children(|root| {
            for (r, fields) in ROW_FIELDS.iter().enumerate() {
                root.spawn((
                    Node {
                        display: Display::None,
                        flex_direction: FlexDirection::Row,
                        flex_wrap: FlexWrap::Wrap,
                        align_items: AlignItems::Center,
                        // Each row, and each wrapped line of it, centred.
                        justify_content: JustifyContent::Center,
                        column_gap: px(FIELD_GAP),
                        row_gap: px(ROW_GAP),
                        min_height: px(ROW_H),
                        ..default()
                    },
                    StatusRow(r as u8),
                ))
                .with_children(|row| {
                    for f in fields.iter() {
                        spawn_slot(
                            row,
                            Slot {
                                row: r as u8,
                                field: *f,
                            },
                        );
                    }
                });
            }
        });
}

/// The fields of row `row` (`ids`: the shown rows' numbers).
fn fields_of<'a>(ids: &[u8], rows: &'a [Vec<Field>], row: u8) -> &'a [Field] {
    ids.iter()
        .position(|r| *r == row)
        .and_then(|i| rows.get(i))
        .map_or(&[], |v| v.as_slice())
}

fn set_display(node: &mut Node, show: bool) {
    let want = if show { Display::Flex } else { Display::None };
    if node.display != want {
        node.display = want;
    }
}

/// The colour of a damage icon (with the accessibility palette).
fn damage_color(s: Status, access: Option<&crate::access::Accessibility>) -> Color {
    let [r, g, b] = damage_rgb(s);
    let c = Color::srgb(r, g, b);
    access.map_or(c, |a| crate::access::transform(c, a, false))
}

/// Fills the rows from the view (after the HUD decided the layout).
#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system: disjoint UI queries
pub(crate) fn update(
    view: Res<RideView>,
    units: Res<Units>,
    layout: Option<Res<crate::hud_fit::HudLayout>>,
    panel: Res<crate::hud::TopPanelWidth>,
    icons: Option<Res<HudIcons>>,
    access: Option<Res<crate::access::Accessibility>>,
    mut status: ResMut<HudStatus>,
    slot_heart: Option<ResMut<crate::heart_hud::HeartSlot>>,
    mut nodes: ParamSet<(
        Query<&mut Node, With<StatusRoot>>,
        Query<(&StatusRow, &mut Node)>,
        Query<(&Slot, &mut Node)>,
        Query<(&SlotSep, &mut Node)>,
        Query<(&SlotIcon, &mut Node, &mut ImageNode, &mut UiTransform)>,
        Query<(&DamageIcon, &mut ImageNode, &mut BackgroundColor)>,
    )>,
    mut values: Query<(&SlotValue, &mut TextSpan), Without<SlotUnit>>,
    mut unit_spans: Query<(&SlotUnit, &mut TextSpan), Without<SlotValue>>,
    mut marks: Query<(&DamageMark, &mut Text)>,
) {
    let mobile = layout.as_deref().is_some_and(|l| l.compact);
    let line = status_line(&view, *units, mobile);
    let width = if panel.0 > 0.0 {
        panel.0
    } else {
        layout.as_deref().map_or(1280.0, |l| l.ui_px.x) * 0.94
    };
    let inner = width - 2.0 * crate::hud::PANEL_PAD;
    let rows_now = line
        .as_ref()
        .map(|l| rows(l, mobile, inner))
        .unwrap_or_default();
    // Which row index each shown row is.
    let row_ids: &[u8] = if mobile { &[1, 2] } else { &[0] };
    let fields_in = |row: u8| fields_of(row_ids, &rows_now, row);
    for mut n in &mut nodes.p0() {
        set_display(&mut n, line.is_some());
    }
    for (r, mut n) in &mut nodes.p1() {
        let fields = fields_in(r.0);
        set_display(&mut n, !fields.is_empty());
        let wrap = line
            .as_ref()
            .map_or(FlexWrap::Wrap, |l| row_wrap(l, fields, inner));
        if n.flex_wrap != wrap {
            n.flex_wrap = wrap;
        }
        // A row that wraps is as high as its lines: the panel around it
        // measured one line only, and its lower lines ran over the edge.
        let height = px(line
            .as_ref()
            .map_or(ROW_H, |l| rows_height(l, &[fields.to_vec()], inner)));
        if n.min_height != height {
            n.min_height = height;
        }
    }
    for (s, mut n) in &mut nodes.p2() {
        set_display(&mut n, fields_in(s.row).contains(&s.field));
    }
    for (s, mut n) in &mut nodes.p3() {
        let fields = fields_in(s.0.row);
        let sep = fields
            .iter()
            .position(|f| *f == s.0.field)
            .is_some_and(|i| separators(fields)[i]);
        set_display(&mut n, sep);
    }
    let shade = |c: Color| {
        access
            .as_deref()
            .map_or(c, |a| crate::access::transform(c, a, false))
    };
    if let Some(l) = &line {
        for (s, mut n, mut img, mut tf) in &mut nodes.p4() {
            let icon = match s.0.field {
                Field::Weather => l.weather,
                Field::Wind => l.wind_deg.map(|_| Icon::Wind),
                f => f.icon(),
            };
            let handle = icon.and_then(|i| icons.as_deref().and_then(|h| h.get(i)));
            set_display(&mut n, icon.is_some());
            if let Some(h) = handle
                && img.image != *h
            {
                img.image = h.clone();
            }
            let color = shade(Color::srgb(0.92, 0.92, 0.92));
            if img.color != color {
                img.color = color;
            }
            let rot = Rot2::degrees(if s.0.field == Field::Wind {
                l.wind_deg.unwrap_or(0.0)
            } else {
                0.0
            });
            if tf.rotation != rot {
                tf.rotation = rot;
            }
        }
        if let Some(d) = l.damage {
            for (k, mut img, mut bg) in &mut nodes.p5() {
                let (s, flash) = if k.1 {
                    (d.rider, d.rider_flash)
                } else {
                    (d.bike, d.bike_flash)
                };
                if let Some(icons) = icons.as_deref() {
                    let h = if k.1 { &icons.rider } else { &icons.bike };
                    if img.image != *h {
                        img.image = h.clone();
                    }
                }
                let c = damage_color(s, access.as_deref());
                if img.color != c {
                    img.color = c;
                }
                let still = access.as_deref().is_some_and(|a| a.reduced_motion);
                let f = if still { 0.0 } else { flash.clamp(0.0, 1.0) };
                let want = BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.45 * f));
                if *bg != want {
                    *bg = want;
                }
            }
            for (m, mut t) in &mut marks {
                let s = if m.1 { d.rider } else { d.bike };
                let want = damage_mark(s);
                if t.0 != want {
                    t.0 = want.to_string();
                }
            }
        }
    }
    for (s, mut t) in &mut values {
        let v = line
            .as_ref()
            .and_then(|l| l.get(s.0.field))
            .map_or("", |i| i.value.as_str());
        if t.0 != v {
            t.0 = v.to_string();
        }
    }
    for (s, mut t) in &mut unit_spans {
        let u = line
            .as_ref()
            .and_then(|l| l.get(s.0.field))
            .map_or(String::new(), |i| {
                if i.unit.is_empty() {
                    String::new()
                } else {
                    format!(" {}", i.unit)
                }
            });
        if t.0 != u {
            t.0 = u;
        }
    }
    if let Some(mut h) = slot_heart {
        let heart = rows_now.iter().any(|r| r.contains(&Field::Heart));
        h.set_if_neq(crate::heart_hud::HeartSlot(heart));
    }
    let text = line
        .as_ref()
        .map(|l| {
            rows_now
                .iter()
                .filter(|r| !r.is_empty())
                .map(|r| l.text(r))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    let new = HudStatus {
        line,
        rows: rows_now,
        text,
    };
    status.set_if_neq(new);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::RiderView;
    use ocw_core::RiderId;
    use ocw_world::Route;

    pub(crate) fn rider() -> RiderView {
        RiderView {
            id: RiderId(1),
            name: "Ada Rider".into(),
            state: ocw_sim::RiderState {
                distance: 4830.0,
                speed: 9.0,
                ..default()
            },
            power_w: 245.0,
            cadence_rpm: Some(88.0),
            heart_rate_bpm: Some(142.0),
            is_local: true,
            bike: Default::default(),
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        }
    }

    /// A ride with everything: a route with its distance to go, the
    /// weather and the wind, damage on.
    pub(crate) fn full_view() -> RideView {
        let mut v = RideView::new(Route::test_hills());
        v.riders.push(rider());
        v.elapsed_s = 4325.0;
        v.climbing_m = Some(812.0);
        v.route_to_go_m = Some(31_700.0);
        let mut w = crate::weather::tests::view_of("windy");
        w.rider_wind = Some(RelativeWind {
            head_mps: 3.3,
            cross_mps: 0.0,
        });
        v.weather = Some(w);
        v.damage = Some(crate::damage_hud::tests::fresh());
        v
    }

    /// The longest line the layout tests use: every field, long values.
    pub(crate) fn longest(mobile: bool) -> StatusLine {
        let mut v = full_view();
        v.riders[0].state.speed = 22.0;
        v.riders[0].power_w = 1245.0;
        v.riders[0].cadence_rpm = Some(118.0);
        v.riders[0].heart_rate_bpm = Some(188.0);
        v.climbing_m = Some(4049.0);
        v.riders[0].state.distance = 148_300.0;
        v.route_to_go_m = Some(131_700.0);
        v.elapsed_s = 36_000.0 + 3725.0;
        let mut l = status_line(&v, Units::Metric, mobile).unwrap();
        let road = if mobile {
            ROAD_CHARS_MOBILE
        } else {
            ROAD_CHARS
        };
        // A long road name and a negative gradient.
        for i in &mut l.items {
            match i.field {
                Field::Road => i.value = cut("Carretera General del Norte de Tenerife", road),
                Field::Grade => i.value = "-12.5".into(),
                Field::Weather => i.value = "-14".into(),
                _ => {}
            }
        }
        l
    }

    /// The fields in the desktop's order, with their texts; to go only
    /// with a route, the damage icons only with damage on, the heart only
    /// with a heart rate.
    #[test]
    fn the_status_line_has_its_fields_in_order() {
        let v = full_view();
        let l = status_line(&v, Units::Metric, false).unwrap();
        assert_eq!(l.fields(), Field::DESKTOP.to_vec(), "every field");
        let t = |f| {
            let i = l.get(f).unwrap();
            format!("{} {}", i.value, i.unit).trim().to_string()
        };
        assert_eq!(t(Field::Speed), "32.4 km/h");
        assert_eq!(t(Field::Power), "245 W");
        assert_eq!(t(Field::Cadence), "88 rpm");
        assert_eq!(t(Field::Heart), "142");
        assert_eq!(t(Field::Time), "1:12:05");
        assert_eq!(t(Field::Climbed), "812 m");
        assert_eq!(t(Field::Distance), "4.8 km");
        assert_eq!(t(Field::ToGo), "31.7 km");
        assert_eq!(t(Field::Road), "Test Hills");
        assert_eq!(
            t(Field::Weather),
            format!("{:.0} °C", v.weather.as_ref().unwrap().state.temperature_c)
        );
        assert_eq!(t(Field::Wind), "12 km/h");
        assert_eq!(l.damage.unwrap().rider, Status::Good);
        // The text with the icons' names: groups apart.
        let text = l.text(&l.fields());
        assert!(text.starts_with("32.4 km/h  245 W | grade "), "{text}");
        assert!(
            text.contains(" | road Test Hills | rider fine bike fine | "),
            "{text}"
        );
        assert!(
            text.contains("| climbed 812 m  distance 4.8 km  togo 31.7 km |"),
            "{text}"
        );
        // The group lines: before the first field of each group only.
        let seps = separators(&l.fields());
        let at: Vec<Field> = l
            .fields()
            .into_iter()
            .zip(seps)
            .filter_map(|(f, s)| s.then_some(f))
            .collect();
        assert_eq!(
            at,
            [
                Field::Grade,
                Field::Climbed,
                Field::Road,
                Field::Damage,
                Field::Weather
            ]
        );
        // A free ride: no distance to go; damage off: no icons; no strap:
        // no heart; no weather: neither weather nor wind.
        let mut free = full_view();
        free.route_to_go_m = None;
        free.free_ride = true;
        free.damage = None;
        free.riders[0].heart_rate_bpm = None;
        free.weather = None;
        let f = status_line(&free, Units::Metric, false).unwrap();
        for gone in [
            Field::ToGo,
            Field::Damage,
            Field::Heart,
            Field::Weather,
            Field::Wind,
        ] {
            assert!(!f.has(gone), "{gone:?}");
        }
        assert_eq!(
            f.fields(),
            [
                Field::Speed,
                Field::Power,
                Field::Grade,
                Field::Cadence,
                Field::Time,
                Field::Climbed,
                Field::Distance,
                Field::Road
            ]
        );
        // No own rider, or flying: no status line.
        assert!(status_line(&RideView::new(Route::test_hills()), Units::Metric, false).is_none());
        // Imperial.
        let i = status_line(&v, Units::Imperial, false).unwrap();
        assert_eq!(i.get(Field::Speed).unwrap().unit, "mph");
        assert_eq!(i.get(Field::Climbed).unwrap().unit, "ft");
        assert_eq!(i.get(Field::ToGo).unwrap().unit, "mi");
    }

    /// The keys' part and reversing stay beside the power.
    #[test]
    fn the_power_shows_the_keys_and_reverse() {
        let mut v = full_view();
        v.key_power_w = 100.0;
        let l = status_line(&v, Units::Metric, false).unwrap();
        assert_eq!(l.get(Field::Power).unwrap().unit, "W +100 keys");
        v.key_power_w = 0.0;
        v.riders[0].power_w = -75.0;
        let l = status_line(&v, Units::Metric, false).unwrap();
        assert_eq!(l.get(Field::Power).unwrap().value, "-75");
        assert_eq!(l.get(Field::Power).unwrap().unit, "W REVERSE");
    }

    /// The damage icons: white and unmarked when fine, then yellow, orange
    /// and red, each with its mark – never colour alone.
    #[test]
    fn the_damage_icons_have_a_mark_beside_the_colour() {
        let mut v = full_view();
        let d = v.damage.as_mut().unwrap();
        d.rider.status = Status::Serious;
        d.bike.status = Status::Critical;
        d.bike.flash = 0.8;
        let l = status_line(&v, Units::Metric, false).unwrap();
        let icons = l.damage.unwrap();
        assert_eq!(
            (icons.rider, icons.bike),
            (Status::Serious, Status::Critical)
        );
        assert_eq!(icons.bike_flash, 0.8);
        assert_eq!(damage_mark(Status::Good), "");
        let mut marks = Vec::new();
        let mut colours = Vec::new();
        for s in [Status::Warning, Status::Serious, Status::Critical] {
            assert!(!damage_mark(s).is_empty(), "{s:?}");
            assert!(crate::font::covers(damage_mark(s)));
            marks.push(damage_mark(s));
            colours.push(damage_rgb(s));
        }
        marks.dedup();
        assert_eq!(marks.len(), 3, "each level its own mark");
        let white = damage_rgb(Status::Good);
        assert!(white.iter().all(|c| *c > 0.9));
        // Yellow, orange, red: less and less green.
        assert!(colours[0][1] > colours[1][1] && colours[1][1] > colours[2][1]);
    }

    /// The wind arrow turns with the rider's heading: a headwind points
    /// down (at the rider), a tailwind up, wind from the right points left,
    /// from the left right; calm: no arrow.
    #[test]
    fn the_wind_arrow_is_relative_to_the_heading() {
        let at = |head: f64, cross: f64| {
            wind_arrow_deg(&RelativeWind {
                head_mps: head,
                cross_mps: cross,
            })
        };
        assert_eq!(at(5.0, 0.0), Some(180.0), "headwind: down");
        assert_eq!(at(-5.0, 0.0), Some(0.0), "tailwind: up");
        // From the right (blowing towards the left: cross < 0): left.
        assert_eq!(at(0.0, -5.0), Some(270.0));
        assert_eq!(at(0.0, 5.0), Some(90.0), "from the left: right");
        let d = at(3.0, 3.0).unwrap();
        assert!((d - 135.0).abs() < 1e-3, "{d}");
        assert_eq!(at(0.1, 0.1), None, "calm");
        // The same through the view: the rider's own wind, whatever the
        // world's wind direction.
        let mut v = full_view();
        for (head, cross, want) in [(4.0, 0.0, 180.0), (0.0, -4.0, 270.0)] {
            v.weather.as_mut().unwrap().rider_wind = Some(RelativeWind {
                head_mps: head,
                cross_mps: cross,
            });
            v.weather.as_mut().unwrap().state.wind_from_deg = 37.0;
            let l = status_line(&v, Units::Metric, false).unwrap();
            assert_eq!(l.wind_deg, Some(want));
        }
        v.weather.as_mut().unwrap().rider_wind = Some(RelativeWind::default());
        let l = status_line(&v, Units::Metric, false).unwrap();
        assert_eq!(l.wind_deg, None);
        assert_eq!(l.get(Field::Wind).unwrap().value, "calm");
    }

    #[test]
    fn the_weather_picks_its_icon() {
        assert_eq!(weather_icon(Condition::Clear, false), Icon::Sun);
        assert_eq!(weather_icon(Condition::Clear, true), Icon::Moon);
        assert_eq!(weather_icon(Condition::Fair, true), Icon::FairNight);
        assert_eq!(weather_icon(Condition::Overcast, false), Icon::Cloud);
        assert_eq!(weather_icon(Condition::HeavyRain, false), Icon::Rain);
        assert_eq!(weather_icon(Condition::Thunderstorm, true), Icon::Thunder);
        assert_eq!(weather_icon(Condition::Sleet, false), Icon::Snow);
        assert_eq!(weather_icon(Condition::Fog, false), Icon::Fog);
        // The road's name is cut with an ellipsis the font has.
        assert_eq!(cut("Route de l'Envalira", 30), "Route de l'Envalira");
        let c = cut("Carretera General del Norte de Tenerife", ROAD_CHARS);
        assert_eq!(c.chars().count(), ROAD_CHARS);
        assert!(c.ends_with('…') && crate::font::covers(&c));
        assert!(crate::font::covers("°C"));
    }

    /// The phone: weather, wind, speed and power (and the damage icons) on
    /// row 1, the road and the compact fields on row 2 – those that do not
    /// fit left out from the end; climbed and the distances not at all.
    #[test]
    fn the_phone_has_two_lean_rows() {
        let v = full_view();
        let l = status_line(&v, Units::Metric, true).unwrap();
        assert_eq!(
            l.get(Field::Wind).unwrap().unit,
            "",
            "the wind without its unit"
        );
        let wide = rows(&l, true, 2000.0);
        assert_eq!(
            wide,
            vec![
                vec![
                    Field::Weather,
                    Field::Wind,
                    Field::Speed,
                    Field::Power,
                    Field::Damage
                ],
                vec![
                    Field::Road,
                    Field::Grade,
                    Field::Cadence,
                    Field::Heart,
                    Field::Time
                ],
            ]
        );
        // Narrower: the time goes first, then the heart rate …
        let all = row_width(&l, &wide[1]);
        let r = rows(&l, true, all - 1.0);
        assert_eq!(
            r[1],
            [Field::Road, Field::Grade, Field::Cadence, Field::Heart]
        );
        // … the road and row 1 always stay.
        let r = rows(&l, true, 260.0);
        assert!(
            r[1].starts_with(&[Field::Road]) || r[1].starts_with(&[Field::Damage, Field::Road])
        );
        for row in &r {
            assert!(!row.contains(&Field::Climbed) && !row.contains(&Field::Distance));
        }
        // Narrower and narrower: parts leave in one order and never come
        // back, every row fits, the speed and the power stay.
        let long = longest(true);
        let mut last = usize::MAX;
        for inner in (205..900).rev().map(|w| w as f32) {
            let r = rows(&long, true, inner);
            for row in &r {
                assert!(row_width(&long, row) <= inner, "{inner}: {row:?}");
            }
            assert!(r[0].ends_with(&[Field::Speed, Field::Power]) || r[0].contains(&Field::Damage));
            let order: Vec<Field> = Field::MOBILE_2
                .into_iter()
                .filter(|f| *f != Field::Damage || r[1].contains(f))
                .collect();
            assert!(order.starts_with(&r[1]), "{inner}: from the end {r:?}");
            // (The damage icons change rows once.)
            let n = r.concat().iter().filter(|f| **f != Field::Damage).count();
            assert!(n <= last, "{inner}: {r:?}");
            last = n;
        }
        // The phone's rows at 430 and 360 CSS px each fit one line.
        for css in [430.0f32, 360.0] {
            let lay = crate::hud_fit::HudLayout::of(Vec2::new(css, css * 2.1), 1.0);
            let inner = lay.ui_px.x - 2.0 * 12.0 - 2.0 * crate::hud::PANEL_PAD;
            let long = longest(true);
            let r = rows(&long, true, inner);
            for row in &r {
                assert!(row_width(&long, row) <= inner, "{css}: {row:?}");
                assert_eq!(wrapped(&long, row, inner), 1);
            }
            assert!(r[1].contains(&Field::Grade), "{css}: {r:?}");
        }
    }

    /// Regression (a phone's picture, 2026-12-23): a row that fits its
    /// panel stays one line whatever the panel's width is rounded to; one
    /// that does not fit wraps. In the app's own layout: the slots' rows.
    #[test]
    fn a_row_that_fits_never_wraps() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<Units>()
            .init_resource::<HudStatus>()
            .insert_resource(full_view())
            .insert_resource(crate::hud::TopPanelWidth(503.0))
            .insert_resource(crate::hud_fit::HudLayout::of(Vec2::new(402.0, 760.0), 1.0))
            .add_systems(Startup, |mut c: Commands| {
                c.spawn(Node::default()).with_children(spawn);
            })
            .add_systems(Update, update);
        let wraps = |app: &mut App| {
            app.update();
            let mut q = app.world_mut().query::<(&StatusRow, &Node)>();
            let mut v: Vec<_> = q
                .iter(app.world())
                .filter(|(_, n)| n.display == Display::Flex)
                .map(|(r, n)| (r.0, n.flex_wrap, n.min_height))
                .collect();
            v.sort_by_key(|(r, _, _)| *r);
            v
        };
        assert_eq!(
            wraps(&mut app),
            [
                (1, FlexWrap::NoWrap, px(ROW_H)),
                (2, FlexWrap::NoWrap, px(ROW_H))
            ]
        );
        // A narrow desktop window: its one row wraps, and is as high as its
        // three lines.
        app.insert_resource(crate::hud_fit::HudLayout::of(Vec2::new(900.0, 700.0), 1.0));
        let three = px(3.0 * ROW_H + 2.0 * ROW_GAP);
        assert_eq!(wraps(&mut app), [(0, FlexWrap::Wrap, three)]);
        app.insert_resource(crate::hud::TopPanelWidth(4000.0));
        assert_eq!(wraps(&mut app), [(0, FlexWrap::NoWrap, px(ROW_H))]);
    }
}
