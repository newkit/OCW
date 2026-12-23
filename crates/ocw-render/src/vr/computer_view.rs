//! What the VR bike computer shows (spec 3.2 *VR (H4)*), pure: the navi's
//! screens ([`crate::navi_screens`]) for a display that is only 9 to 12°
//! wide from the saddle.
//!
//! The screens, their order, their fields and the automatic switches are
//! the desktop navi's own (one [`NaviScreens`], the same settings); only
//! the drawing differs, because a headset shows about 14 to 25 pixels per
//! degree: every text spans at least [`computer::LEGIBLE_DEG`]
//! ([`computer::MIN_FONT_PX`] of the layout), at most two fields side by
//! side, whole words cut to what fits.
//!
//! From top to bottom: the screen's title with its number (or AUTO) and
//! the clock; the gradient as an LED bar; a status row when there is
//! something to say (voice call, sensor bridge, damage, frame time); speed
//! and power, unless the screen has both itself; the next turn; the screen
//! ([`Body`]). With the navi hidden (the step after the last screen) speed,
//! power and the elevation profile stay, as on the desktop.
//!
//! [`ComputerView`] is all that is drawn: the screen is drawn again only
//! when it changes ([`Redraw`]), and looked at [`LOOK_S`] apart.

use std::collections::BTreeSet;

use bevy::prelude::*;
use ocw_map::labels::{PlaceLabel, navi_label_font, navi_labels_with};
use ocw_map::navi::Banner;
use ocw_map::style::{Shade, scale_bar};
use ocw_map::view::NaviView;
use ocw_world::{ElevationProfile, GradeBand, ProfileSpec, Track};
use ocw_xr::computer::{self, MIN_FONT_PX};

use crate::RideView;
use crate::damage_hud::{DamageWidgetView, status_color};
use crate::heart_hud::PINK;
use crate::hud::{Units, band_color, profile_bars};
use crate::hud_icons::Icon;
use crate::navi_config::NaviValue;
use crate::navi_map::NaviMapFrame;
use crate::navi_screens::{FieldSource, NaviField, NaviScreen, NaviScreens, screen_view};

/// The height of a line of text (em).
pub const LINE_EM: f32 = 1.05;
/// Character width of the HUD's font (Fira Mono, em).
const EM: f32 = 0.6;
/// The layout's size (px).
pub const W: f32 = computer::TEXTURE_PX.0 as f32;
pub const H: f32 = computer::TEXTURE_PX.1 as f32;
/// Around the screen and between its rows.
pub const PAD: f32 = 4.0;
pub const GAP: f32 = 4.0;
/// The rows' heights.
pub const TOP_H: f32 = 54.0;
pub const LED_H: f32 = 14.0;
pub const STATUS_H: f32 = 52.0;
pub const HEADER_H: f32 = 88.0;
pub const BANNER_H: f32 = 72.0;
pub const LINE_H: f32 = 52.0;
/// A cell's inner margin (each side) and its label row's height.
pub const CELL_PAD: f32 = 3.0;
pub const LABEL_H: f32 = 50.0;
/// The label's icon and the turn's arrow.
pub const ICON_PX: f32 = 44.0;
pub const ARROW_FONT: f32 = 64.0;
pub const DISTANCE_FONT: f32 = 56.0;
/// The largest value.
const VALUE_MAX: f32 = 170.0;
/// Bars of a profile, and the most of everything the screen holds.
pub const BARS: usize = 40;
pub const LEDS: usize = 7;
pub const MAX_CELLS: usize = crate::navi_config::MAX_FIELDS;
pub const MAX_LINES: usize = 6;
pub const MAX_DOTS: usize = 8;
pub const MAX_NAMES: usize = 3;

/// The map: layout px per map point (the desktop navi's 240 points wide),
/// and per point of its names (their least, 10 points, is
/// [`MIN_FONT_PX`]).
pub const MAP_K: f32 = (W - 2.0 * PAD) / crate::navi_map::MAP_W;
pub const NAME_K: f32 = MIN_FONT_PX / 10.0;

pub const FG: Color = Color::srgb(0.93, 0.95, 0.92);
pub const DIM: Color = Color::srgb(0.66, 0.72, 0.70);

/// How many characters of a font fit into `room` px.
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

/// `s` in lines of at most `n` characters, broken between words, at most
/// `most` lines (the last one cut).
pub fn wrap(s: &str, n: usize, most: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in s.split_whitespace() {
        match out.last_mut() {
            Some(l) if l.chars().count() + 1 + word.chars().count() <= n => {
                l.push(' ');
                l.push_str(word);
            }
            _ => out.push(word.to_string()),
        }
    }
    if out.len() > most {
        let rest = out.split_off(most.max(1) - 1).join(" ");
        out.push(rest);
    }
    out.into_iter().map(|l| fit(&l, n)).collect()
}

/// The sky's HUD clock ("☼ 18:42 x600", "◐ 21:40 paused") without the
/// time machine's word.
pub fn clock(hud: &str) -> String {
    hud.split_whitespace().take(2).collect::<Vec<_>>().join(" ")
}

/// The rider's and the bike's status in at most 11 characters: "R●100
/// B◆62" – the status icon (never colour alone) and the condition.
pub fn damage_short(d: &DamageWidgetView) -> String {
    format!(
        "R{}{} B{}{}",
        d.rider.status.icon(),
        d.rider.pct,
        d.bike.status.icon(),
        d.bike.pct
    )
}

/// The status row: a voice call first; a sensor bridge that does not send;
/// damage; else the frame time. `None`: no row.
pub fn status_text(
    voice: &str,
    link: &str,
    damage: Option<&DamageWidgetView>,
    frame: &str,
) -> Option<String> {
    let bridge = ["Bridge wait", "Bridge err", "No bridge"].contains(&link);
    let hurt = damage.filter(|d| d.rider.pct < 100 || d.bike.pct < 100);
    let s = if !voice.is_empty() {
        voice.to_string()
    } else if bridge {
        link.to_string()
    } else if let Some(d) = hurt {
        damage_short(d)
    } else {
        frame.to_string()
    };
    (!s.is_empty()).then(|| fit(&s, chars_in(W - 2.0 * PAD - 12.0, MIN_FONT_PX)))
}

/// One field of the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct CellView {
    pub label: String,
    pub value: String,
    pub unit: String,
    pub icon: Option<Icon>,
    /// The icon turned (degrees clockwise; the wind's arrow).
    pub turn_deg: f32,
    pub color: Color,
    /// The whole width of the screen.
    pub wide: bool,
}

impl CellView {
    fn of(f: NaviField, wide: bool) -> Self {
        Self {
            label: f.label.to_string(),
            value: f.value,
            unit: f.unit,
            icon: f.icon,
            turn_deg: f.turn_deg.unwrap_or(0.0),
            color: FG,
            wide,
        }
    }
}

/// The next turn.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnView {
    /// The arrow (degrees, + right).
    pub deg: i32,
    pub distance: String,
    pub street: String,
}

impl TurnView {
    /// The banner in the row's width: the distance whole, the street cut.
    pub fn of(b: &Banner) -> Self {
        let distance = b.distance.clone().unwrap_or_default();
        let mut room = W - 2.0 * PAD - 24.0 - ARROW_FONT;
        if !distance.is_empty() {
            room -= distance.chars().count() as f32 * DISTANCE_FONT * EM + 14.0;
        }
        Self {
            deg: (b.angle_deg.unwrap_or(0.0) / 5.0).round() as i32 * 5,
            street: fit(&b.street, chars_in(room, MIN_FONT_PX)),
            distance,
        }
    }
}

/// A place name on the map: its box (layout px: left, top, width) and font.
#[derive(Debug, Clone, PartialEq)]
pub struct NameView {
    pub text: String,
    pub at: [f32; 3],
    pub font: f32,
}

/// The Map screen: the navi's ring textures in a pose rounded to what the
/// eye can tell apart, so that standing still draws nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct MapView {
    pub frame: NaviView,
    pub base: AssetId<Image>,
    pub route: AssetId<Image>,
    pub rev: u64,
    pub shade: Shade,
    /// The arrow and the north mark (degrees clockwise on the screen).
    pub arrow_deg: i32,
    pub north_deg: i32,
    /// Other riders (layout px) and whether it is the Echo rider.
    pub dots: Vec<([f32; 2], bool)>,
    pub names: Vec<NameView>,
    /// The scale bar (layout px) and its length.
    pub scale: (f32, String),
}

/// The map screen's size in map points for a body `height` px high.
pub fn map_points(height: f32) -> [f32; 2] {
    [(W - 2.0 * PAD) / MAP_K, (height / MAP_K).max(1.0)]
}

/// The size (map points) the ring textures must cover: the highest map the
/// screen ever has (no status row).
pub fn largest_map() -> [f32; 2] {
    map_points(body_height(false, true))
}

/// The map of `frame` in a body `height` px high. `previous`: the names
/// shown before (they stay while they can).
pub fn map_view(
    frame: &NaviMapFrame,
    labels: &[PlaceLabel],
    view: &RideView,
    height: f32,
    imperial: bool,
    previous: &mut BTreeSet<u32>,
) -> MapView {
    let round = |v: f64, step: f64| (v / step).round() * step;
    let degree = 1f64.to_radians();
    let mpp = f64::from(((frame.m_per_px.max(0.05).ln() * 50.0).round() / 50.0).exp() as f32);
    let nview = NaviView {
        rider: [round(frame.at[0], mpp * 0.5), round(frame.at[1], mpp * 0.5)],
        heading: round(frame.heading, degree),
        m_per_px: mpp,
        size: map_points(height),
        anchor_uv: frame.anchor_uv,
    };
    let dots = view
        .riders
        .iter()
        .filter(|r| !r.is_local)
        .filter_map(|r| {
            let s = view.track(r.id).sample(r.state.distance);
            let p = s.offset_position(r.state.lateral_offset);
            let at = nview.to_screen([p[0], p[2]]);
            nview.inside(at, 5.0, 9.0).then_some((
                [(at[0] * MAP_K).round(), (at[1] * MAP_K).round()],
                Some(r.id) == view.echo,
            ))
        })
        .take(MAX_DOTS)
        .collect();
    // The names on the same map in larger points: fewer, readable.
    let k = f64::from(NAME_K / MAP_K);
    let large = NaviView {
        size: [
            nview.size[0] * MAP_K / NAME_K,
            nview.size[1] * MAP_K / NAME_K,
        ],
        m_per_px: mpp * k,
        ..nview
    };
    let (w, h) = (large.size[0], large.size[1]);
    let a = large.anchor();
    let arrow = 8.0;
    let marks = [
        ([w - 14.0, 0.0], [w, 16.0]),
        ([0.0, h - 18.0], [44.0, h]),
        ([a[0] - arrow, a[1] - arrow], [a[0] + arrow, a[1] + arrow]),
    ];
    let shown = navi_labels_with(
        labels,
        &large,
        &marks,
        1.0,
        previous,
        &frame.crossed,
        MAX_NAMES,
    );
    *previous = shown.iter().map(|l| l.index as u32).collect();
    let names = shown
        .iter()
        .map(|l| NameView {
            text: labels[l.index].text(),
            at: [
                (l.min[0] * NAME_K).round(),
                (l.min[1] * NAME_K).round(),
                ((l.max[0] - l.min[0]) * NAME_K).round(),
            ],
            font: navi_label_font(labels[l.index].rank).0 * NAME_K,
        })
        .collect();
    let (bar, label) = scale_bar(mpp, 70.0, imperial);
    let north = nview.north();
    MapView {
        frame: nview,
        base: frame.base.id(),
        route: frame.route.id(),
        rev: frame.rev,
        shade: frame.shade,
        arrow_deg: (frame.arrow - nview.heading).to_degrees().round() as i32,
        north_deg: north[0].atan2(-north[1]).to_degrees().round() as i32,
        dots,
        names,
        scale: ((bar as f32 * MAP_K).round(), label),
    }
}

/// The screen under the header, from top to bottom: the map, or a profile
/// (share of the height, colour), fields and lines of text.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Body {
    pub map: Option<MapView>,
    pub bars: Vec<(f32, Color)>,
    /// The rider on the profile (share of its width).
    pub rider_at: Option<f32>,
    pub cells: Vec<CellView>,
    pub lines: Vec<(String, Color)>,
}

/// Everything the screen shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ComputerView {
    pub title: String,
    pub clock: String,
    pub status: Option<String>,
    /// Speed with its unit and power, where the screen has not both.
    pub header: Option<(String, String, String)>,
    pub turn: Option<TurnView>,
    pub night: bool,
    pub body: Body,
    pub toast: Option<String>,
    pub band: Option<GradeBand>,
    /// LEDs lit (1 per 2 % of gradient).
    pub leds: usize,
}

/// Where the screen reads from.
pub struct ComputerSource<'a> {
    pub fields: FieldSource<'a>,
    pub screens: &'a NaviScreens,
    /// The screen the navi shows (`None`: hidden) and whether by itself.
    pub screen: Option<NaviScreen>,
    pub automatic: bool,
    pub link: &'a str,
    pub frame: &'a str,
    pub voice: &'a str,
    pub toast: Option<String>,
    /// The heart rate rises now (its pink, as in the HUD).
    pub heart_rising: bool,
    pub map: Option<(&'a NaviMapFrame, &'a [PlaceLabel])>,
}

/// The body's height with the rows above it.
pub fn body_height(status: bool, header: bool) -> f32 {
    let mut h = H - 2.0 * PAD - TOP_H - LED_H - BANNER_H - 3.0 * GAP;
    if status {
        h -= STATUS_H + GAP;
    }
    if header {
        h -= HEADER_H + GAP;
    }
    h
}

/// The title: "RIDE 2/5", by itself "CLIMB AUTO"; hidden nothing.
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

/// The elevation profile of the HUD in [`BARS`] bars and the rider's place
/// on it.
pub fn elevation_bars(track: &dyn Track, rider_m: f64) -> (Vec<(f32, Color)>, f32) {
    let p = ElevationProfile::sample(track, rider_m, &ProfileSpec::default());
    let all = profile_bars(&p);
    let per = (all.len() as f32 / BARS as f32).max(1.0);
    let bars = (0..BARS)
        .map(|i| {
            let from = ((i as f32 * per) as usize).min(all.len());
            let to = (((i + 1) as f32 * per) as usize).min(all.len());
            all[from..to]
                .iter()
                .flatten()
                .max_by(|a, b| a.level.total_cmp(&b.level))
                .map_or((0.0, Color::NONE), |v| {
                    (
                        (v.level as f32 * 100.0).round() / 100.0,
                        band_color(v.band, v.behind),
                    )
                })
        })
        .collect();
    (bars, p.rider_frac as f32)
}

/// The Status screen's cells and lines with damage on: the rider's and the
/// bike's condition, the weather, then what matters most – a stop under
/// way, the rider's effect, the damaged parts.
fn damage_body(d: &DamageWidgetView, body: &mut Body, room: usize) {
    let meter = |label: &str, m: &crate::damage_hud::MeterView| CellView {
        label: label.into(),
        value: format!("{}{}", m.status.icon(), m.pct),
        unit: "%".into(),
        icon: None,
        turn_deg: 0.0,
        color: status_color(m.status),
        wide: false,
    };
    body.cells
        .splice(0..0, [meter("Rider", &d.rider), meter("Bike", &d.bike)]);
    let warn = status_color(ocw_sim::damage::Status::Warning);
    let mut lines: Vec<(String, Color)> = d
        .stop
        .iter()
        .map(|s| (s.clone(), warn))
        .chain(d.rider_effect.iter().map(|e| (e.clone(), FG)))
        .collect();
    lines.extend(
        d.groups
            .iter()
            .filter(|g| g.status != ocw_sim::damage::Status::Good)
            .map(|g| (crate::damage_hud::group_text(g), status_color(g.status))),
    );
    let n = chars_in(W - 2.0 * PAD - 12.0, MIN_FONT_PX);
    body.lines
        .extend(lines.into_iter().take(room).map(|(s, c)| (fit(&s, n), c)));
}

/// The screen now.
pub fn computer_view(from: &ComputerSource, names: &mut BTreeSet<u32>) -> ComputerView {
    let f = &from.fields;
    let view = f.view;
    let config = from.screens.config();
    let mut out = ComputerView {
        title: title(from.screens, from.screen, from.automatic),
        clock: view.sky.as_ref().map(|s| clock(&s.hud)).unwrap_or_default(),
        status: status_text(from.voice, from.link, view.damage.as_ref(), from.frame),
        toast: from.toast.clone(),
        night: from.map.is_some_and(|(m, _)| m.shade == Shade::Night),
        ..default()
    };
    let speed = f.field(NaviValue::Speed, config.max_heart_rate);
    let power = f.field(NaviValue::Power, config.max_heart_rate);
    let Some(local) = view.local() else {
        out.header = Some((speed.value, speed.unit, power.value));
        out.body.lines.push(("Connecting".into(), FG));
        return out;
    };
    let imperial = f.units == Units::Imperial;
    let banner = match &view.flight {
        Some(fl) => crate::navi_map::flight_banner(fl, imperial),
        None => crate::navi_map::make_banner(view, imperial),
    };
    out.turn = Some(TurnView::of(&banner));
    if let Some(t) = f.track {
        let grade = t.sample(local.state.distance).grade;
        out.band = Some(GradeBand::of(grade));
        out.leds = ((grade.abs() * 100.0 / 2.0).ceil() as usize).clamp(1, LEDS);
    }
    // Speed and power are always there: on the screen or over it.
    let own = match from.screen {
        None => true,
        Some(s @ (NaviScreen::Ride | NaviScreen::Totals | NaviScreen::Own(_))) => {
            let v = config.fields(s);
            v.contains(&NaviValue::Speed) && v.contains(&NaviValue::Power)
        }
        Some(_) => false,
    };
    if !own {
        out.header = Some((speed.value.clone(), speed.unit.clone(), power.value.clone()));
    }
    let height = body_height(out.status.is_some(), out.header.is_some());
    let body = &mut out.body;
    match from.screen {
        None => {
            body.cells = vec![CellView::of(speed, true), CellView::of(power, true)];
            if let Some(t) = f.track {
                let (bars, at) = elevation_bars(t, local.state.distance);
                body.bars = bars;
                body.rider_at = Some(at);
            }
        }
        Some(NaviScreen::Map) => {
            body.map = from
                .map
                .map(|(m, l)| map_view(m, l, view, height, imperial, names));
        }
        Some(s) => {
            let sv = screen_view(s, config, f).unwrap_or_default();
            body.bars = sv
                .bars
                .iter()
                .map(|(h, b)| ((h * 100.0).round() / 100.0, band_color(*b, false)))
                .collect();
            let single = sv.columns == 1 || s == NaviScreen::Climb;
            body.cells = sv
                .fields
                .into_iter()
                .enumerate()
                .map(|(i, field)| {
                    let heart = field.label == NaviValue::HeartRate.label();
                    let mut c = CellView::of(field, single && (i == 0 || sv.columns == 1));
                    if heart && from.heart_rising {
                        c.color = Color::srgb(PINK[0], PINK[1], PINK[2]);
                    }
                    c
                })
                .collect();
            if s == NaviScreen::Status {
                let n = chars_in(W - 2.0 * PAD - 12.0, MIN_FONT_PX);
                let mut device = Vec::new();
                if !from.link.is_empty() {
                    device.push((fit(from.link, n), DIM));
                }
                let lines = if view.damage.is_some() { 1 } else { 2 };
                if let Some(d) = &sv.device {
                    device.extend(wrap(d, n, lines).into_iter().map(|l| (l, DIM)));
                }
                if let Some(d) = &view.damage {
                    // Two rows of fields and the lines: the rain has its
                    // place only without damage.
                    body.cells.truncate(2);
                    let room = (4usize).saturating_sub(device.len());
                    damage_body(d, body, room);
                }
                body.lines.extend(device);
                body.lines.truncate(MAX_LINES);
            }
        }
    }
    out
}

/// A cell on the screen (px) and its fonts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellBox {
    pub w: f32,
    pub h: f32,
    pub value: f32,
    pub icon: bool,
    /// The unit stands behind the label ("Speed km/h"), as it would make the
    /// value small beside it.
    pub unit_up: bool,
}

impl CellBox {
    /// The label as shown.
    pub fn label(&self, c: &CellView) -> String {
        if self.unit_up {
            format!("{} {}", c.label, c.unit)
        } else {
            c.label.clone()
        }
    }
}

/// The sizes of the screen's parts.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Layout {
    pub body_h: f32,
    pub bars_h: f32,
    pub header: f32,
    pub cells: Vec<CellBox>,
}

/// The font a value has beside its unit in `room` px, at most `most`.
fn value_font(value: &str, unit: &str, room: f32, most: f32) -> f32 {
    let unit_w = if unit.is_empty() {
        0.0
    } else {
        6.0 + unit.chars().count() as f32 * MIN_FONT_PX * EM
    };
    let chars = value.chars().count().max(1) as f32;
    ((room - unit_w) / (chars * EM)).min(most).floor()
}

/// The layout of `v`: two fields side by side, a wide one (or one left
/// over) alone; the rows share the height.
pub fn layout(v: &ComputerView) -> Layout {
    let body_h = body_height(v.status.is_some(), v.header.is_some());
    let b = &v.body;
    // The rows of fields.
    let mut rows: Vec<Vec<usize>> = Vec::new();
    for (i, c) in b.cells.iter().enumerate() {
        match rows.last_mut() {
            Some(r) if !c.wide && r.len() == 1 && !b.cells[r[0]].wide => r.push(i),
            _ => rows.push(vec![i]),
        }
    }
    let bars_h = if b.bars.is_empty() {
        0.0
    } else {
        (body_h * 0.36).round()
    };
    let mut items = rows.len() + b.lines.len();
    let mut room = body_h - b.lines.len() as f32 * LINE_H;
    if bars_h > 0.0 {
        items += 1;
        room -= bars_h;
    }
    room -= items.saturating_sub(1) as f32 * GAP;
    let row_h = (room / rows.len().max(1) as f32).floor();
    let whole = W - 2.0 * PAD;
    let mut cells = Vec::new();
    for r in &rows {
        let w = if r.len() == 1 {
            whole
        } else {
            (whole - GAP) / 2.0
        };
        let inner = w - 2.0 * CELL_PAD;
        for i in r {
            let c = &b.cells[*i];
            let most = ((row_h - LABEL_H - 6.0) / LINE_EM).min(VALUE_MAX);
            let beside = value_font(&c.value, &c.unit, inner, most);
            let alone = value_font(&c.value, "", inner, most);
            let line = c.label.chars().count() + 1 + c.unit.chars().count();
            let unit_up = !c.unit.is_empty()
                && alone > beside * 1.2
                && line as f32 * MIN_FONT_PX * EM <= inner + 0.5;
            let label = if unit_up {
                line
            } else {
                c.label.chars().count()
            };
            let label_w = label as f32 * MIN_FONT_PX * EM;
            cells.push(CellBox {
                w,
                h: row_h,
                value: if unit_up { alone } else { beside },
                unit_up,
                icon: c.icon.is_some() && ICON_PX + 8.0 + label_w <= inner,
            });
        }
    }
    let header = v.header.as_ref().map_or(0.0, |(s, su, p)| {
        let units = (su.chars().count() + 1) as f32 * MIN_FONT_PX * EM + 12.0;
        let chars = (s.chars().count() + p.chars().count()).max(2) as f32;
        ((whole - 2.0 * 10.0 - 24.0 - units) / (chars * EM))
            .min(HEADER_H - 4.0)
            .floor()
    });
    Layout {
        body_h,
        bars_h,
        header,
        cells,
    }
}

/// The view is looked at again after this time (s): four new pictures a
/// second at most, as a bike computer does.
pub const LOOK_S: f64 = 0.25;
/// Frames drawn per new picture: the second one has what the first frame
/// only sent to the GPU (a new character, a texture).
pub const DRAW_FRAMES: u32 = 2;
/// A new screen (or the start) is drawn until its pipelines are compiled,
/// at most this long (s); the start at least [`START_S`].
pub const SETTLE_S: f64 = 3.0;
pub const START_S: f64 = 2.0;

/// What is shown at once, without waiting for [`LOOK_S`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Urgent {
    pub screen: Option<NaviScreen>,
    pub automatic: bool,
    pub toast: Option<String>,
}

/// Decides when the screen is looked at and when it is drawn.
#[derive(Debug, Clone, Default)]
pub struct Redraw {
    urgent: Option<Urgent>,
    looked_s: f64,
    started_s: f64,
    settle_from: Option<f64>,
    left: u32,
    pub view: Option<ComputerView>,
    /// Pictures made and frames drawn since the headset shows the ride.
    pub pictures: u64,
    pub frames: u64,
}

impl Redraw {
    /// Whether to look at the ride now: something urgent, or time.
    pub fn look(&mut self, now: f64, urgent: &Urgent) -> bool {
        let first = self.urgent.is_none();
        let new = self.urgent.as_ref() != Some(urgent);
        if first {
            self.started_s = now;
        }
        if new {
            let screen = self.urgent.as_ref().map(|u| u.screen);
            if screen != Some(urgent.screen) {
                self.settle_from = Some(now);
            }
            self.urgent = Some(urgent.clone());
        }
        // A clock that went back (a test, a new session) looks again.
        let due = !(0.0..LOOK_S - 1e-6).contains(&(now - self.looked_s));
        if new || due {
            self.looked_s = now;
        }
        new || due
    }

    /// Takes the view looked at; whether it differs from the one drawn.
    pub fn take(&mut self, view: ComputerView) -> bool {
        if self.view.as_ref() == Some(&view) {
            return false;
        }
        self.view = Some(view);
        self.draw_again();
        true
    }

    /// Draws the same view again (the texture has a new size).
    pub fn draw_again(&mut self) {
        self.left = DRAW_FRAMES;
        self.pictures += 1;
    }

    /// Whether this frame is drawn; `pending`: pipelines being compiled.
    pub fn draw(&mut self, now: f64, pending: usize) -> bool {
        if self.view.is_none() {
            return false;
        }
        if let Some(from) = self.settle_from {
            let start = now - self.started_s < START_S;
            let compiling = pending > 0 && now - from < SETTLE_S;
            if !start && !compiling && self.left == 0 {
                self.settle_from = None;
            }
        }
        let on = self.left > 0 || self.settle_from.is_some();
        self.left = self.left.saturating_sub(1);
        self.frames += u64::from(on);
        on
    }
}

#[cfg(test)]
#[path = "computer_view_tests.rs"]
mod tests;
