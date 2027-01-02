//! In-ride heads-up display (Bevy UI, spec §3.2).
//!
//! Gradient feel (spec §3.2): next to the gradient at the rider the main
//! line shows the average over the next 100 m, and a mini elevation
//! profile (bottom left, above the GPS line; console `hud.profile`) shows
//! the road from 150 m behind to 1.5 km ahead, coloured by gradient band
//! ([`GradeBand`]). In free ride both look ahead on the path's
//! [`RidePath::preview`]: the exit currently selected at the next junction,
//! the default exits after it.

use std::sync::Arc;

use bevy::prelude::*;
use ocw_core::{RiderId, mps_to_kmh};
use ocw_world::{ElevationProfile, GradeBand, ProfileSpec, RidePath, Track};

use crate::RideView;

pub struct HudPlugin;

impl Plugin for HudPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<crate::frame_rate::FrameRatePlugin>() {
            app.add_plugins(crate::frame_rate::FrameRatePlugin);
        }
        if !app.is_plugin_added::<crate::stamp::StampPlugin>() {
            app.add_plugins(crate::stamp::StampPlugin);
        }
        if !app.is_plugin_added::<crate::hud_fit::HudFitPlugin>() {
            app.add_plugins(crate::hud_fit::HudFitPlugin);
        }
        if !app.is_plugin_added::<crate::photo_preview::PhotoPreviewPlugin>() {
            app.add_plugins(crate::photo_preview::PhotoPreviewPlugin);
        }
        if !app.is_plugin_added::<crate::net_overlay::NetOverlayPlugin>() {
            app.add_plugins(crate::net_overlay::NetOverlayPlugin);
        }
        if !app.is_plugin_added::<crate::perf_graph::PerfGraphPlugin>() {
            app.add_plugins(crate::perf_graph::PerfGraphPlugin);
        }
        app.init_resource::<ShowFps>()
            .init_resource::<ShowHud>()
            .init_resource::<Units>()
            .init_resource::<ShowProfile>()
            .init_resource::<ShowGps>()
            .init_resource::<HudGpsLine>()
            .init_resource::<LookAhead>()
            .init_resource::<AppKeys>()
            .init_resource::<RideKeys>()
            .init_resource::<TopPanelWidth>()
            .init_resource::<FlightKeysWidth>()
            .init_resource::<HudBoxes>()
            .init_resource::<HudDetails>()
            .init_resource::<KeyHelp>()
            .init_resource::<crate::status_line::HudStatus>()
            .add_message::<bevy::input::keyboard::KeyboardInput>()
            .add_systems(
                Startup,
                (spawn_hud, spawn_recording, crate::hud_icons::make_icons),
            )
            .add_systems(
                Update,
                (
                    update_look_ahead,
                    key_help_keys,
                    (update_hud, crate::status_line::update, update_profile),
                    update_gps,
                    (update_recording, update_strava),
                    show_hud,
                )
                    .chain(),
            )
            .add_systems(
                PostUpdate,
                fit_top_panel.before(bevy::ui::UiSystems::Prepare),
            )
            .add_systems(Last, measure_hud);
        crate::heart_hud::plugin(app);
        app.add_systems(
            Update,
            crate::heart_hud::update_heart
                .after(update_hud)
                .after(crate::status_line::update)
                .before(show_hud),
        );
        add_version_label(app);
    }
}

/// The app's own keys at the end of the HUD's key line (after the ride
/// keys): the desktop's by default; the browser app has no restart,
/// video or screen keys (spec §14 Phase 10).
#[derive(Resource, Clone, Debug, PartialEq, Eq)]
pub struct AppKeys(pub String);

/// The ride's key lines of the HUD and the junction fan's hint, with the
/// keys of the input mapping (spec 3.2.5; `ocw_ui::bindings` writes them
/// from `ocw_client::bindings::Bindings::hud_lines`). The defaults are the
/// default bindings' (a test in `ocw_ui::bindings` checks they match).
#[derive(Resource, Clone, Debug, PartialEq, Eq)]
pub struct RideKeys {
    /// The one short line of a ride's first seconds: what a beginner
    /// needs and the key that shows the rest ([`KeyHelp`]).
    pub short: String,
    /// A route ride.
    pub route: String,
    /// A free ride.
    pub free: String,
    /// A ride without junction choices.
    pub plain: String,
    /// Under the junction fan.
    pub junction: String,
    /// The pad's camera line (spec 3.2.6 C4) …
    pub pad: String,
    /// … shown instead of the keys while a pad is the active device (and
    /// for 5 s after the first pad use in a ride; `ocw_ui::controls`).
    pub pad_active: bool,
}

/// A ride's first line by default (spec 3.2 *The key help*).
pub const SHORT_KEYS: &str = "up: faster, down: slower, left/right: steer | F1 or ?: all keys";
/// The route ride's keys by default.
pub const ROUTE_KEYS: &str = "up: faster, down: slower, left/right: steer, Del/Q PgDn/E: exit (another than the route's leaves it), J: rejoin the route, U: U-turn, A: autodrive";
/// The free ride's keys by default.
pub const FREE_KEYS: &str = "up: faster, down: slower, left/right: steer, Del/Q PgDn/E: exit, U: U-turn, A: autodrive, W: wild";
/// A plain ride's keys by default.
pub const PLAIN_KEYS: &str = "up: faster, down: slower, left/right: steer, A: autodrive, W: wild";
/// The junction fan's key hint by default.
pub const JUNCTION_KEYS: &str = "Del/Q  < exit >  PgDn/E";
/// The pad's camera hint by default (spec 3.2.6 C4; as
/// `ocw_client::bindings::PAD_CAMERA_HINT`).
pub const PAD_KEYS: &str = "R-stick: camera, R3: reset, LB + R-stick: zoom";

impl Default for RideKeys {
    fn default() -> Self {
        Self {
            short: SHORT_KEYS.into(),
            route: ROUTE_KEYS.into(),
            free: FREE_KEYS.into(),
            plain: PLAIN_KEYS.into(),
            junction: JUNCTION_KEYS.into(),
            pad: PAD_KEYS.into(),
            pad_active: false,
        }
    }
}

/// The desktop app's keys in the HUD (P: the photo key, spec 3.2.5).
pub const DESKTOP_KEYS: &str = "mouse: camera, C: camera reset, P: photo, R: restart, V: video | F11: screen | ` or F12: console";

impl Default for AppKeys {
    fn default() -> Self {
        Self(DESKTOP_KEYS.into())
    }
}

/// The build id shown small in the lower right corner (set by the app,
/// e.g. `0.1.0-7d538c0-dirty (debug)`; empty = not shown).
#[derive(Resource, Default, Clone, Debug, PartialEq, Eq)]
pub struct VersionLabel(pub String);

#[derive(Component)]
struct VersionText;

fn add_version_label(app: &mut App) {
    app.init_resource::<VersionLabel>()
        .add_systems(Startup, spawn_version_label)
        .add_systems(Update, update_version_label);
}

fn spawn_version_label(mut commands: Commands, label: Res<VersionLabel>) {
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            bottom: px(4),
            right: px(6),
            ..default()
        },
        Text::new(label.0.clone()),
        TextFont {
            font_size: 11.0.into(),
            ..default()
        },
        TextColor(Color::srgba(1.0, 1.0, 1.0, 0.45)),
        VersionText,
    ));
}

fn update_version_label(label: Res<VersionLabel>, mut text: Query<&mut Text, With<VersionText>>) {
    if label.is_changed() {
        for mut t in &mut text {
            t.0.clone_from(&label.0);
        }
    }
}

/// Whether the FPS counter is shown (console command `fps`, setting
/// `display.fps`): the real, wall-clock render rate ([`crate::frame_rate`]).
#[derive(Resource, Default)]
pub struct ShowFps(pub bool);

/// Whether the HUD is shown (console command `hud`, setting `display.hud`).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShowHud(pub bool);

impl Default for ShowHud {
    fn default() -> Self {
        Self(true)
    }
}

/// Units of speed and distance in the HUD (console command `hud.units`,
/// setting `display.units`).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Units {
    /// km/h and km.
    #[default]
    Metric,
    /// mph and miles.
    Imperial,
}

/// Metres in a mile.
pub const METRES_PER_MILE: f64 = 1609.344;

impl std::str::FromStr for Units {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "metric" => Ok(Self::Metric),
            "imperial" => Ok(Self::Imperial),
            other => Err(format!("unknown units '{other}' (metric, imperial)")),
        }
    }
}

impl Units {
    /// A speed given in km/h, in these units, and its unit.
    pub fn speed(self, kmh: f64) -> (f64, &'static str) {
        match self {
            Self::Metric => (kmh, "km/h"),
            Self::Imperial => (kmh * 1000.0 / METRES_PER_MILE, "mph"),
        }
    }

    /// A distance given in metres, in these units, and its unit.
    pub fn distance(self, m: f64) -> (f64, &'static str) {
        match self {
            Self::Metric => (m / 1000.0, "km"),
            Self::Imperial => (m / METRES_PER_MILE, "mi"),
        }
    }

    /// A height given in metres, in these units, and its unit.
    pub fn height(self, m: f64) -> (f64, &'static str) {
        match self {
            Self::Metric => (m, "m"),
            Self::Imperial => (m / METRES_PER_FOOT, "ft"),
        }
    }

    /// "12.4 km" / "7.7 mi" with `decimals` decimals.
    pub fn distance_text(self, m: f64, decimals: usize) -> String {
        let (v, u) = self.distance(m);
        format!("{v:.decimals$} {u}")
    }

    /// "830 m" / "2723 ft": whole, never "-0".
    pub fn height_text(self, m: f64) -> String {
        let (v, u) = self.height(m);
        format!("{} {u}", ocw_core::rounded(v, 0))
    }

    /// A short way ahead or apart: "350 m" (metric, always metres); in
    /// imperial feet in 10 ft steps below 0.1 mi ("200 ft"), else miles
    /// ("0.5 mi").
    pub fn short_text(self, m: f64) -> String {
        match self {
            Self::Metric => format!("{m:.0} m"),
            Self::Imperial if m.abs() < METRES_PER_MILE / 10.0 => {
                let (ft, u) = self.height(m);
                format!("{} {u}", ocw_core::rounded((ft / 10.0).round() * 10.0, 0))
            }
            Self::Imperial => self.distance_text(m, 1),
        }
    }

    /// A place along a ride: "km 12.4" / "mile 7.7".
    pub fn marker_text(self, m: f64) -> String {
        let name = match self {
            Self::Metric => "km",
            Self::Imperial => "mile",
        };
        format!("{name} {:.1}", self.distance(m).0)
    }

    /// As [`Units::short_text`], with kilometres from 1000 m on ("350 m",
    /// "1.4 km").
    pub fn near_text(self, m: f64) -> String {
        if self == Self::Metric && m.abs() >= 1000.0 {
            self.distance_text(m, 1)
        } else {
            self.short_text(m)
        }
    }
}

/// Metres in a foot.
pub const METRES_PER_FOOT: f64 = 0.3048;

/// The distance ridden with the ride's climbing next to it (spec 3.2
/// *Climbing next to the distance*): "12.34 km ↑ 1234 m", "7.67 mi ↑ 4049
/// ft"; only the distance while the climbing is unknown. One field of the
/// place line: no " | " or ", " inside, so it is never broken apart.
pub fn ridden_text(distance_m: f64, climbing_m: Option<f64>, units: Units) -> String {
    let (distance, unit) = units.distance(distance_m);
    match climbing_m {
        Some(c) => {
            let (up, up_unit) = units.height(c.max(0.0));
            format!("{distance:.2} {unit} ↑ {up:.0} {up_unit}")
        }
        None => format!("{distance:.2} {unit}"),
    }
}

/// The bike computer's panel at the top left.
#[derive(Component)]
pub struct HudTopPanel;

/// The column at the top right: the timestamp, REC, the app message, the
/// FPS counter, the voice status panel, the photo preview.
#[derive(Component)]
pub struct HudTopRight;

/// The margin between the HUD's top panels and the window edges (px).
const TOP_MARGIN_PX: f32 = 12.0;
/// The narrowest the top panel gets (px): its text wraps below that.
const TOP_PANEL_MIN_PX: f32 = 160.0;

/// The widest the top-left panel may be (in UI px, as `Val::Px`), so it
/// ends a margin left of the top-right column: `window_px` and `right_px`
/// are physical pixels, `inverse_scale` the UI's (window scale factor ×
/// `UiScale`)⁻¹ – the HUD size setting (spec §3.2.1 M9) scales both
/// panels, never into each other.
pub fn top_panel_max_px(window_px: f32, right_px: f32, inverse_scale: f32) -> f32 {
    ((window_px - right_px) * inverse_scale - 3.0 * TOP_MARGIN_PX).max(TOP_PANEL_MIN_PX)
}

/// How wide the top panel may be (UI px) so that it can stand centred:
/// `room` ([`top_panel_max_px`], from the left margin to the top-right
/// column) less what the column takes on the right, mirrored on the left.
/// A status line that needs more (`needed`: its row's width with the
/// padding) gets up to the whole room, so it keeps its one row and moves
/// left of the centre just enough ([`top_panel_left`]); where the centred
/// width is less than 80 % of `room` (1280 px with the FPS counter) the
/// whole room too, so the line wraps into two rows and not three.
pub fn top_panel_width(ui_w: f32, room: f32, needed: f32) -> f32 {
    let right = ui_w - TOP_MARGIN_PX - room;
    let centred = (ui_w - 2.0 * right).min(room).floor();
    if centred < 0.8 * room {
        room
    } else if needed > centred {
        needed.ceil().min(room)
    } else {
        centred
    }
}

/// Where the top panel's left edge goes (UI px): centred on the window
/// (decided 2026-12-21, H1), but never further right than its room left
/// of the top-right column (`room`: [`top_panel_max_px`] from the left
/// margin) and never left of the margin. `ui_w` is the UI's width,
/// `panel_w` the panel's own width.
pub fn top_panel_left(ui_w: f32, panel_w: f32, room: f32) -> f32 {
    let centred = (ui_w - panel_w) / 2.0;
    let most = (TOP_MARGIN_PX + room - panel_w).max(TOP_MARGIN_PX);
    centred.clamp(TOP_MARGIN_PX, most)
}

/// Keeps the top panel clear of the top-right column (regression:
/// at 150 % HUD size the bike computer ran into the FPS counter) and
/// centres it as far as that leaves room ([`top_panel_left`]). On a
/// narrow compact HUD (a phone in portrait, [`crate::hud_fit`]) the panel
/// takes the whole width and the column moves below it, on the right; so it
/// does wherever the column leaves less than the narrowest panel.
/// While the page's log is open, what stands where its buttons go moves
/// below the row ([`below_log_buttons`]); for the page's Devices button
/// after the row the panel moves aside ([`beside_devices`]).
#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system: disjoint UI queries
fn fit_top_panel(
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    safe: Option<Res<crate::safe_area::SafeArea>>,
    layout: Option<Res<crate::hud_fit::HudLayout>>,
    right: Query<&ComputedNode, With<HudTopRight>>,
    panel_size: Query<&ComputedNode, With<HudTopPanel>>,
    mut panel: Query<(&mut Node, &mut UiTransform), (With<HudTopPanel>, Without<HudTopRight>)>,
    mut column: Query<&mut Node, (With<HudTopRight>, Without<HudTopPanel>)>,
    mut width: ResMut<TopPanelWidth>,
    status: Option<Res<crate::status_line::HudStatus>>,
    scale: Option<Res<UiScale>>,
    touch: Option<Res<crate::touch_hud::TouchHud>>,
    touch_layout: Option<Res<crate::touch_hud::TouchLayout>>,
    (view, mut keys_width): (Option<Res<RideView>>, Option<ResMut<FlightKeysWidth>>),
) {
    /// The status line's widest row with the panel's padding (UI px).
    fn needed(status: Option<&crate::status_line::HudStatus>) -> f32 {
        status
            .and_then(|s| s.line.as_ref().map(|l| (l, &s.rows)))
            .map_or(0.0, |(line, rows)| {
                rows.iter()
                    .map(|r| crate::status_line::row_width(line, r))
                    .fold(0.0, f32::max)
                    + 2.0 * PANEL_PAD
            })
    }
    let (Ok(w), Ok(r)) = (windows.single(), right.single()) else {
        return;
    };
    // The UI's width in physical px (inside the safe area, spec §3.2.3).
    let ui_w = crate::safe_area::ui_area(w, safe.as_deref()).1.x * w.scale_factor();
    // A column so wide that the narrowest panel has no room beside it (the
    // performance graph on an upright tablet at 150 %) goes below it too.
    let beside = (ui_w - r.size().x) * r.inverse_scale_factor() - 3.0 * TOP_MARGIN_PX;
    let narrow = layout.is_some_and(|l| l.narrow) || beside < TOP_PANEL_MIN_PX;
    let max = if narrow {
        ui_w * r.inverse_scale_factor() - 2.0 * TOP_MARGIN_PX
    } else {
        top_panel_max_px(ui_w, r.size().x, r.inverse_scale_factor())
    };
    // Not wider than the window either (the panel's 94 vw).
    let room = max.min(ui_w * r.inverse_scale_factor() * 0.94).floor();
    // Centred at the top, as far as the column leaves room (H1).
    let ui_px = ui_w * r.inverse_scale_factor();
    let row_width = needed(status.as_deref());
    let max = if narrow {
        room
    } else {
        top_panel_width(ui_px, room, row_width)
    };
    width.set_if_neq(TopPanelWidth(max));
    // Unicorn mode with the inspection panel at the right: beside it.
    let inspecting =
        !narrow && view.is_some_and(|v| v.flight.as_ref().is_some_and(|f| !f.panel.is_empty()));
    if let Some(k) = keys_width.as_mut() {
        k.set_if_neq(FlightKeysWidth(
            inspecting.then(|| flight_keys_width(ui_px)),
        ));
    }
    let own = panel_size.single().ok().filter(|_| !inspecting);
    let left = own.map_or(TOP_MARGIN_PX, |p| {
        let pw = (p.size().x * p.inverse_scale_factor()).min(max);
        top_panel_left(ui_px, pw, room).round()
    });
    let k = scale.as_deref().map_or(1.0, |s| s.0).max(0.1);
    let off = crate::safe_area::ui_offset(Some(w), safe.as_deref());
    let in_ui = |[x, y, bw, bh]: [f32; 4]| {
        let min = (Vec2::new(x, y) - off) / k;
        Rect::from_corners(min, min + Vec2::new(bw, bh) / k)
    };
    let touch = touch.as_deref().filter(|t| !t.menu_open);
    let left_handed = touch.is_some_and(|t| t.left_handed);
    let at = touch.and(touch_layout.as_deref());
    let console = at.and_then(|l| l.console).map(in_ui);
    // (The page's own buttons after it, as one box.)
    let devices = at.and_then(|l| {
        let mut it = [l.devices, l.here].into_iter().flatten().map(in_ui);
        let first = it.next()?;
        Some(it.fold(first, |a, b| a.union(b)))
    });
    // The console button while the page's log is open (UI px).
    let log = console.filter(|_| touch.is_some_and(|t| t.console == Some(true)));
    let make_room = |home: Rect| {
        let below_log = log.and_then(|c| below_log_buttons(home, c, k, left_handed));
        let below_devices = || {
            let (c, d) = console.zip(devices)?;
            let hit = clear_of_row(home, c, left_handed) && !d.intersect(home).is_empty();
            hit.then_some(d.max.y + 6.0)
        };
        below_log.or_else(below_devices).unwrap_or(home.min.y)
    };
    let (left, panel_top) = match panel_size.single() {
        Ok(p) if !narrow => {
            let size = p.size() * p.inverse_scale_factor();
            let min = Vec2::new(left, TOP_MARGIN_PX);
            let home = Rect::from_corners(min, min + size);
            let left = match console.zip(devices) {
                Some((c, d)) => beside_devices(home, c, d, room, left_handed).round(),
                None => left,
            };
            let home = Rect::new(left, home.min.y, left + size.x, home.max.y);
            (left, make_room(home).round())
        }
        _ => (left, TOP_MARGIN_PX),
    };
    // A switch to or from Wild adds or removes several fields at once.
    // ComputedNode still has the previous width. Anchor the riding panel
    // by its centre or right edge so layout uses this frame's width. Keep
    // the explicit positions for panels that dodge touch controls.
    let (left, shift) = if !narrow && !inspecting && console.is_none() && row_width > 0.0 {
        let limit = TOP_MARGIN_PX + room;
        if (ui_px + row_width.min(max)) / 2.0 > limit {
            (limit, percent(-100.0))
        } else {
            (ui_px / 2.0, percent(-50.0))
        }
    } else {
        (left, px(0.0))
    };
    for (mut n, mut transform) in &mut panel {
        if transform.translation.x != shift {
            transform.translation.x = shift;
        }
        let want = Val::Px(max);
        if n.max_width != want {
            n.max_width = want;
        }
        let want = px(left);
        if n.left != want {
            n.left = want;
        }
        let want = px(panel_top);
        if n.top != want {
            n.top = want;
        }
    }
    let top = match (narrow, panel_size.single()) {
        (true, Ok(p)) => {
            let top = column_top_below(p.size().y * p.inverse_scale_factor());
            let size = r.size() * r.inverse_scale_factor();
            let right = ui_px - TOP_MARGIN_PX;
            make_room(Rect::new(right - size.x, top, right, top + size.y))
        }
        _ => TOP_MARGIN_PX,
    };
    for mut n in &mut column {
        let want = px(top.round());
        if n.top != want {
            n.top = want;
        }
    }
}

/// `home` lies beyond the row's own buttons, on the far side of the console
/// button: the row's place ([`crate::touch_hud::corner_row`]) does not
/// depend on it, whatever its height.
fn clear_of_row(home: Rect, console: Rect, left_handed: bool) -> bool {
    if left_handed {
        home.max.x <= console.min.x
    } else {
        home.min.x >= console.max.x
    }
}

/// The left edge (UI px) of the top panel `home` with the page's own
/// buttons (Devices, *Where I am*) at `devices`, right after the console button (a phone held
/// sideways, the panel beside the row): it moves on just enough to stand
/// clear of the button, a gap apart, where its room (`room`:
/// [`top_panel_max_px`] from the left margin) allows, else it stays (and
/// goes below the row). A panel over the row's own buttons stays too: the
/// row stands below that one.
pub fn beside_devices(
    home: Rect,
    console: Rect,
    devices: Rect,
    room: f32,
    left_handed: bool,
) -> f32 {
    let gap = 6.0;
    let in_line = home.min.y < devices.max.y && home.max.y > devices.min.y;
    if !in_line || !clear_of_row(home, console, left_handed) {
        return home.min.x;
    }
    let (left, fits) = if left_handed {
        let left = home.min.x.min(devices.min.x - gap - home.width());
        (left, left >= TOP_MARGIN_PX)
    } else {
        let left = home.min.x.max(devices.max.x + gap);
        (left, left + home.width() <= TOP_MARGIN_PX + room)
    };
    if fits { left } else { home.min.x }
}

/// The top (UI px) of a box of the HUD that moves below the button row
/// while the page's log is open, because its place `home` is where the log
/// buttons go – on from the console button `console` to the screen's edge
/// ([`crate::touch_hud::log_strip`]); `None` where it is not in the way.
/// The row stays where it is, so the finger that opened the log can close
/// it. Decided by `home`, never by where the box is now, so it does not
/// jump back and forth.
pub fn below_log_buttons(
    home: Rect,
    console: Rect,
    ui_scale: f32,
    left_handed: bool,
) -> Option<f32> {
    let strip = crate::touch_hud::log_strip(console, ui_scale, left_handed);
    let hit = home.width() > 0.0 && home.height() > 0.0 && !strip.intersect(home).is_empty();
    hit.then_some(console.max.y + 6.0)
}

/// Where the top-right column starts (UI px) below a top panel `panel_h`
/// UI px high (the narrow compact HUD).
pub fn column_top_below(panel_h: f32) -> f32 {
    TOP_MARGIN_PX + panel_h + 6.0
}

/// Where the HUD's main boxes are on the window (logical px – CSS px in
/// the browser: `[left, top, width, height]`, `None` while hidden) and how
/// many lines the top panel has: for the browser's layout checks
/// (`window.ocw.hudLayout()`, spec 3.2 *Phone layout*).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct HudBoxes {
    pub top_panel: Option<[f32; 4]>,
    pub top_right: Option<[f32; 4]>,
    /// The printed lines of the top-right column that show (the time
    /// stamp, REC, the app message, Strava, the FPS counter), top to
    /// bottom, and the voice status panel under them
    /// ([`crate::voice_panel`]; [`HudBoxes::voice_clear`]).
    pub top_right_lines: Vec<[f32; 4]>,
    pub voice_panel: Option<[f32; 4]>,
    pub profile: Option<[f32; 4]>,
    /// The GPS line under the profile.
    pub gps: Option<[f32; 4]>,
    /// The touch steering's first-ride tip (`crate::touch_hud`).
    pub touch_tip: Option<[f32; 4]>,
    /// The small lines in the top panel (the providers' credits).
    pub credit: Option<[f32; 4]>,
    /// The box of the echo test and the voice notices, lower left
    /// (`crate::voice`).
    pub voice_box: Option<[f32; 4]>,
    /// The junction fan's panel (`crate::junction`), near a junction.
    pub junction_fan: Option<[f32; 4]>,
    /// The big line's and the small lines' count.
    pub big_lines: usize,
    pub small_lines: usize,
    /// The top panel's text (big, then small).
    pub text: String,
}

impl HudBoxes {
    /// Whether the voice status panel lies clear under the column's
    /// printed lines (`Ok` also while it is hidden).
    pub fn voice_clear(&self) -> Result<(), String> {
        match (self.voice_panel, self.top_right) {
            (Some(p), Some(c)) => crate::voice_panel::clear_below(p, &self.top_right_lines, c),
            (Some(_), None) => Err("the panel shows without the column".into()),
            (None, _) => Ok(()),
        }
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system: disjoint UI queries
fn measure_hud(
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    safe: Option<Res<crate::safe_area::SafeArea>>,
    scale: Option<Res<UiScale>>,
    nodes: Query<(
        Entity,
        &ComputedNode,
        &UiGlobalTransform,
        &InheritedVisibility,
        Has<HudTopPanel>,
        Has<HudTopRight>,
        (Has<ProfilePanel>, Has<HudGps>),
        Has<crate::touch_hud::TipPanel>,
        Has<HudSmallText>,
        Has<crate::voice::Panel>,
        Has<crate::junction::Overlay>,
    )>,
    big: Query<&Text, (With<HudText>, Without<HudSmallText>)>,
    small: Query<&Text, (With<HudSmallText>, Without<HudText>)>,
    status: Option<Res<crate::status_line::HudStatus>>,
    column: Query<&Children, With<HudTopRight>>,
    column_boxes: Query<(
        &ComputedNode,
        &UiGlobalTransform,
        &InheritedVisibility,
        Has<crate::voice_panel::VoicePanelRoot>,
    )>,
    made_way: Option<Res<crate::junction_clear::MadeWay>>,
    mut boxes: ResMut<HudBoxes>,
) {
    let off_px = crate::safe_area::ui_offset(windows.single().ok(), safe.as_deref());
    let k = scale.map_or(1.0, |s| s.0);
    let mut out = HudBoxes::default();
    // The column's printed lines, down to the voice status panel.
    for child in column.iter().flat_map(|c| c.iter()) {
        let Ok((c, t, v, voice)) = column_boxes.get(child) else {
            continue;
        };
        if v.get() && c.size().x > 0.0 && c.size().y > 0.0 {
            let inv = c.inverse_scale_factor();
            let size = c.size() * inv * k;
            let min = t.translation * inv * k - size * 0.5 + off_px;
            let r = [min.x, min.y, size.x, size.y];
            if voice {
                out.voice_panel = Some(r);
            } else {
                out.top_right_lines.push(r);
            }
        }
        if voice {
            // What follows (the photo preview) is below the panel.
            break;
        }
    }
    for (e, c, t, v, top, right, (profile, gps), tip, credit, voice, fan) in &nodes {
        // (The profile keeps its place while it is off for the junction
        // choice: the fan is placed beside it.)
        let off = profile && made_way.as_ref().is_some_and(|m| m.contains(e));
        if !(top || right || profile || gps || tip || credit || voice || fan)
            || !(v.get() || off)
            || c.size().x <= 0.0
        {
            continue;
        }
        let inv = c.inverse_scale_factor();
        let size = c.size() * inv * k;
        let min = t.translation * inv * k - size * 0.5 + off_px;
        let r = Some([min.x, min.y, size.x, size.y]);
        if top {
            out.top_panel = r;
        } else if right {
            out.top_right = r;
        } else if gps {
            out.gps = r;
        } else if tip {
            out.touch_tip = r;
        } else if credit {
            out.credit = r;
        } else if voice {
            out.voice_box = r;
        } else if fan {
            out.junction_fan = r;
        } else {
            out.profile = r;
        }
    }
    // The status line's rows (riding), else the flight panel's line.
    let b = match status.as_deref() {
        Some(st) if st.line.is_some() => st.text.clone(),
        _ => big.single().map(|t| t.0.clone()).unwrap_or_default(),
    };
    let s = small.single().map(|t| t.0.clone()).unwrap_or_default();
    out.big_lines = b.lines().count();
    out.small_lines = s.lines().count();
    out.text = format!("{b}\n{s}");
    boxes.set_if_neq(out);
}

/// The HUD's panels (hidden with `hud off`).
#[derive(Component)]
pub(crate) struct HudPanel;

/// Shows or hides the HUD panels.
fn show_hud(show: Res<ShowHud>, mut panels: Query<&mut Visibility, With<HudPanel>>) {
    let want = if show.0 {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    for mut v in &mut panels {
        if *v != want {
            *v = want;
        }
    }
}

/// Whether the GPS line is shown (console command `hud.gps`, setting
/// `display.gps`; on by default). The line needs a position: routes
/// without a geographic origin (the built-in test routes) have none. A
/// phone's compact HUD has no room for it ([`update_gps`]).
#[derive(Resource)]
pub struct ShowGps(pub bool);

impl Default for ShowGps {
    fn default() -> Self {
        Self(true)
    }
}

/// The GPS line the HUD shows now (`None`: hidden) – for the browser
/// test's page hook and the tests.
#[derive(Resource, Default, Debug, Clone, PartialEq)]
pub struct HudGpsLine(pub Option<String>);

/// Font size of the GPS line and its box's padding above and below (UI px).
const GPS_FONT: f32 = 15.0;
const GPS_PAD_Y: f32 = 4.0;
/// The gap between the parts of the bottom-left column (UI px).
const COLUMN_GAP: f32 = 6.0;
/// How much higher the elevation profile stands with the GPS line under it
/// (UI px); what stands above the profile moves up as far.
pub(crate) const GPS_ROW: f32 = GPS_FONT * LINE_HEIGHT + 2.0 * GPS_PAD_Y + COLUMN_GAP;

/// Whether the elevation profile is shown (console command `hud.profile`).
#[derive(Resource)]
pub struct ShowProfile(pub bool);

impl Default for ShowProfile {
    fn default() -> Self {
        Self(true)
    }
}

/// How far the HUD looks ahead (m): the profile's reach.
const LOOK_AHEAD_M: f64 = 1500.0;

/// A little beyond the visible profile, to prepare the next junctions.
#[cfg(not(target_arch = "wasm32"))]
const WARM_AHEAD_M: f64 = LOOK_AHEAD_M + 400.0;

/// The local rider's path ahead for the HUD (free ride: the
/// [`RidePath::preview`], rebuilt when the path or the selected exit
/// changes; route mode: `None`, the route is known).
#[derive(Resource, Default)]
pub struct LookAhead {
    key: Option<(usize, u64, u64, Option<usize>)>,
    rider_m: f64,
    path: Option<Arc<RidePath>>,
}

impl LookAhead {
    /// What the HUD looks ahead on for rider `id` (the local rider).
    pub fn track<'a>(&'a self, view: &'a RideView, id: RiderId) -> &'a dyn Track {
        match &self.path {
            Some(p) => p.as_ref(),
            None => view.track(id),
        }
    }
}

pub(crate) fn update_look_ahead(
    view: Res<RideView>,
    mut ahead: ResMut<LookAhead>,
    #[cfg(not(target_arch = "wasm32"))] mut warm: Local<Option<bevy::tasks::Task<()>>>,
) {
    let path = view
        .local()
        .filter(|_| !view.wild)
        .and_then(|l| Some((view.paths.get(&l.id)?, l)));
    let Some((path, local)) = path else {
        if ahead.key.is_some() {
            *ahead = LookAhead::default();
        }
        return;
    };
    let d = local.state.distance;
    // The rider's current choice at the next junction (not yet locked).
    let first = view
        .junction
        .as_ref()
        .filter(|j| !j.locked)
        .map(|j| j.selected);
    let key = (
        Arc::as_ptr(path) as usize,
        path.next_index(),
        path.end_m().to_bits(),
        first,
    );
    // Reaching too short by now (the rider rode on): look again.
    let reach = ahead.path.as_ref().map_or(path.end_m(), |p| p.end_m());
    let stale = reach < d + LOOK_AHEAD_M && (d - ahead.rider_m).abs() > 50.0;
    if ahead.key == Some(key) && !stale {
        return;
    }
    ahead.key = Some(key);
    ahead.rider_m = d;
    ahead.path = path.preview(d, LOOK_AHEAD_M, first).map(Arc::new);

    // The next preview can need junction surfaces and road overlaps for
    // the first time. Let one native worker populate the network caches.
    // Discard its path so a turn always takes effect in the current frame.
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(shown) = &ahead.path
        && (d + LOOK_AHEAD_M..d + WARM_AHEAD_M).contains(&shown.end_m())
        && warm.as_ref().is_none_or(|task| task.is_finished())
        && let Some(pool) = bevy::tasks::AsyncComputeTaskPool::try_get()
    {
        let shown = shown.clone();
        *warm = Some(pool.spawn(async move {
            let _ = shown.preview(d, WARM_AHEAD_M, None);
        }));
    }
}

#[derive(Component)]
struct HudText;

#[derive(Component, Clone, Copy)]
pub(crate) struct HudSmallText;

/// The "REC" indicator row (top right, only while recording).
#[derive(Component)]
struct RecRow;

/// The blinking red dot of the indicator.
#[derive(Component)]
struct RecDot;

#[derive(Component)]
struct RecText;

/// The app message under the indicator ([`RideView::app_message`]).
#[derive(Component)]
struct AppMessageText;

const REC_RED: Color = Color::srgb(1.0, 0.22, 0.18);

/// The GPS line, bottom-left.
#[derive(Component)]
pub(crate) struct HudGps;

/// The elevation profile box (bottom left, above the GPS line).
#[derive(Component)]
pub(crate) struct ProfilePanel;

/// The bottom-left column (the elevation profile, the GPS line, and above
/// them the live aircraft's credit, [`crate::aircraft`]): its children
/// flow, so nothing in it overlaps.
#[derive(Component)]
pub(crate) struct HudBottomLeft;

#[derive(Component)]
struct ProfileCaption;

/// Bar `i` of the profile (from slot `i` to `i + 1`).
#[derive(Component)]
struct ProfileBar(usize);

/// The rider's position in the profile.
#[derive(Component)]
struct ProfileRider;

/// The profile's chart (its width follows the compact HUD).
#[derive(Component)]
struct ProfileChart;

/// Size of the profile chart (logical px).
const PROFILE_W: f32 = 300.0;

/// The profile chart's size (UI px) in a HUD `ui` UI px large: 300 × 56,
/// and on a compact HUD (a phone) at most 40 % of the width and half the
/// height wide and 44 high, so it stays off the road in the middle and
/// the navigation map finds room beside it. Where that leaves a junction's
/// arrows just too little room beside it (an upright phone from 360 px on),
/// it is narrower still: what touches the arrows goes while they show (spec
/// 2.2.1).
pub fn profile_size(ui: Vec2, compact: bool) -> Vec2 {
    if compact {
        Vec2::new(
            PROFILE_W
                .min((ui.x * 0.4).min(ui.y * 0.5))
                .min(
                    match crate::junction::room_beside_fan(ui.x) - PROFILE_AROUND {
                        room if room >= PROFILE_MIN_W => room,
                        _ => PROFILE_W,
                    },
                )
                .floor(),
            PROFILE_H_COMPACT,
        )
    } else {
        Vec2::new(PROFILE_W, PROFILE_H)
    }
}

/// The profile's place from the edge and its box's padding (UI px).
const PROFILE_AROUND: f32 = 12.0 + 2.0 * 8.0;
/// The narrowest compact profile (UI px).
const PROFILE_MIN_W: f32 = 140.0;
/// The compact profile's height (UI px).
const PROFILE_H_COMPACT: f32 = 44.0;
const PROFILE_H: f32 = 56.0;
/// The lowest point of the profile keeps this much of the height.
const PROFILE_BASE: f64 = 0.08;

#[derive(Component)]
struct HudGpsText;

pub(crate) fn spawn_hud(mut commands: Commands) {
    // Bottom left: the elevation profile above the GPS line (the version
    // label is bottom right, the REC indicator top right).
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                bottom: px(12),
                left: px(12),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::FlexStart,
                row_gap: px(COLUMN_GAP),
                ..default()
            },
            HudPanel,
            HudBottomLeft,
            // The workout panel stays above it, or replaces it where it
            // has no other room (spec 3.2 Q1).
            crate::workout::YieldsToWorkout,
        ))
        .with_children(|col| {
            spawn_profile(col);
            col.spawn((
                Node {
                    padding: UiRect::axes(px(8), px(GPS_PAD_Y)),
                    border_radius: BorderRadius::all(px(4)),
                    display: Display::None,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
                HudGps,
            ))
            .with_child((
                Text::new(""),
                TextFont {
                    font_size: GPS_FONT.into(),
                    ..default()
                },
                TextColor(Color::srgb(0.85, 0.85, 0.85)),
                HudGpsText,
            ));
        });
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: px(12),
                left: px(12),
                // Never wider than the window (12 px margins at 400 px and
                // up); Bevy wraps text that is still too long. Narrowed to
                // the room left of the top-right column ([`fit_top_panel`]).
                max_width: Val::Vw(94.0),
                padding: UiRect::all(px(PANEL_PAD)),
                flex_direction: FlexDirection::Column,
                row_gap: px(4),
                border_radius: BorderRadius::all(px(6)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
            HudPanel,
            HudTopPanel,
            crate::navi_map::MapAvoid,
        ))
        .with_children(|hud| {
            // The flight panel's line (unicorn mode) and "Connecting...";
            // hidden while riding: the status line shows then.
            hud.spawn((
                Text::new(""),
                TextFont {
                    font_size: BIG_FONT.into(),
                    ..default()
                },
                TextColor(Color::WHITE),
                HudText,
            ));
            // The status line (spec 3.2 *The status line*, H1).
            crate::status_line::spawn(hud);
            hud.spawn((
                Text::new(""),
                TextFont {
                    font_size: SMALL_FONT.into(),
                    ..default()
                },
                TextColor(Color::srgb(0.8, 0.8, 0.8)),
                HudSmallText,
            ));
        });
}

/// Colour of a profile bar of gradient band `band` (dimmed behind the
/// rider): blue descents, green flat, yellow, orange, red, and wine-red
/// walls – the usual climb-profile colours.
pub fn band_color(band: GradeBand, behind: bool) -> Color {
    let (r, g, b) = match band {
        GradeBand::Descent => (0.35, 0.62, 0.95),
        GradeBand::Flat => (0.35, 0.78, 0.38),
        GradeBand::Moderate => (0.96, 0.84, 0.25),
        GradeBand::Hard => (0.98, 0.55, 0.16),
        GradeBand::VeryHard => (0.90, 0.20, 0.16),
        GradeBand::Wall => (0.62, 0.08, 0.30),
    };
    Color::srgba(r, g, b, if behind { 0.4 } else { 0.92 })
}

/// One bar of the profile: its height (fraction of the chart), gradient
/// band and whether it is behind the rider.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProfileBarView {
    pub level: f64,
    pub band: GradeBand,
    pub behind: bool,
}

/// The bars of `profile`, one per pair of neighbouring slots; `None` where
/// the road is not known (before the start, after a route's finish).
pub fn profile_bars(profile: &ElevationProfile) -> Vec<Option<ProfileBarView>> {
    let n = profile.heights.len().saturating_sub(1);
    (0..n)
        .map(|i| {
            let (a, b) = (
                profile.level(i, PROFILE_BASE)?,
                profile.level(i + 1, PROFILE_BASE)?,
            );
            Some(ProfileBarView {
                level: (a + b) / 2.0,
                band: GradeBand::of(profile.grade(i)?),
                behind: (i as f64 + 0.5) / n as f64 <= profile.rider_frac,
            })
        })
        .collect()
}

/// The profile caption: "next 1.5 km  +86 m  -12 m" (climbing and
/// descending ahead).
pub fn profile_caption(profile: &ElevationProfile, ahead_m: f64, units: Units) -> String {
    let (up, down) = profile.ahead_gain_loss();
    format!(
        "next {}  +{}  {}",
        units.distance_text(ahead_m, 1),
        units.height_text(up),
        units.height_text(-down)
    )
}

fn spawn_profile(parent: &mut ChildSpawnerCommands) {
    let spec = ProfileSpec::default();
    let bars = ((spec.behind_m + spec.ahead_m) / spec.spacing_m).round() as usize;
    parent
        .spawn((
            Node {
                display: Display::None,
                flex_direction: FlexDirection::Column,
                row_gap: px(3),
                padding: UiRect::axes(px(8), px(5)),
                border_radius: BorderRadius::all(px(4)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
            ProfilePanel,
        ))
        .with_children(|panel| {
            panel.spawn((
                Text::new(""),
                TextFont {
                    font_size: 12.0.into(),
                    ..default()
                },
                TextColor(Color::srgb(0.8, 0.8, 0.8)),
                ProfileCaption,
            ));
            panel
                .spawn((
                    Node {
                        width: px(PROFILE_W),
                        max_width: Val::Vw(60.0),
                        height: px(PROFILE_H),
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::FlexEnd,
                        ..default()
                    },
                    ProfileChart,
                ))
                .with_children(|chart| {
                    for i in 0..bars {
                        chart.spawn((
                            Node {
                                width: Val::Percent(100.0 / bars as f32),
                                height: Val::Percent(0.0),
                                ..default()
                            },
                            BackgroundColor(Color::NONE),
                            ProfileBar(i),
                        ));
                    }
                    chart.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Percent(0.0),
                            top: px(0),
                            width: px(2),
                            height: Val::Percent(100.0),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.9)),
                        ProfileRider,
                    ));
                });
        });
}

type BarParts = (
    &'static ProfileBar,
    &'static mut Node,
    &'static mut BackgroundColor,
);

#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system: disjoint UI queries
fn update_profile(
    view: Res<RideView>,
    show: Res<ShowProfile>,
    ahead: Res<LookAhead>,
    layout: Option<Res<crate::hud_fit::HudLayout>>,
    units: Res<Units>,
    mut chart: Query<
        &mut Node,
        (
            With<ProfileChart>,
            Without<ProfilePanel>,
            Without<ProfileBar>,
            Without<ProfileRider>,
        ),
    >,
    mut panel: Query<
        &mut Node,
        (
            With<ProfilePanel>,
            Without<ProfileBar>,
            Without<ProfileRider>,
        ),
    >,
    mut bars: Query<BarParts, (Without<ProfilePanel>, Without<ProfileRider>)>,
    mut rider: Query<
        &mut Node,
        (
            With<ProfileRider>,
            Without<ProfilePanel>,
            Without<ProfileBar>,
        ),
    >,
    mut caption: Query<&mut Text, With<ProfileCaption>>,
) {
    let Ok(mut panel) = panel.single_mut() else {
        return;
    };
    let local = view.local().filter(|_| show.0 && !view.wild);
    let display = if local.is_some() {
        Display::Flex
    } else {
        Display::None
    };
    if panel.display != display {
        panel.display = display;
    }
    let Some(local) = local else {
        return;
    };
    if let (Ok(mut c), Some(l)) = (chart.single_mut(), layout.as_deref()) {
        let size = profile_size(l.ui_px, l.compact);
        let (w, h) = (px(size.x), px(size.y));
        if c.width != w || c.height != h {
            c.width = w;
            c.height = h;
        }
    }
    let spec = ProfileSpec::default();
    let track = ahead.track(&view, local.id);
    let profile = ElevationProfile::sample(track, local.state.distance, &spec);
    let views = profile_bars(&profile);
    for (bar, mut node, mut color) in &mut bars {
        let (h, c) = match views.get(bar.0).copied().flatten() {
            Some(v) => (
                Val::Percent((v.level * 100.0) as f32),
                band_color(v.band, v.behind),
            ),
            None => (Val::Percent(0.0), Color::NONE),
        };
        if node.height != h {
            node.height = h;
        }
        if color.0 != c {
            color.0 = c;
        }
    }
    if let Ok(mut node) = rider.single_mut() {
        let left = Val::Percent((profile.rider_frac * 100.0) as f32);
        if node.left != left {
            node.left = left;
        }
    }
    if let Ok(mut text) = caption.single_mut() {
        let mut line = profile_caption(&profile, spec.ahead_m, *units);
        if layout.as_deref().is_some_and(|l| l.compact) {
            // (The box is as wide as its text at least.)
            line = line.replace("  ", " ");
        }
        if text.0 != line {
            text.0 = line;
        }
    }
}

/// The recording indicator's text: "REC 0:12" (minutes:seconds, hours
/// in front from one hour on).
pub fn recording_label(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 {
        format!("REC {}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("REC {}:{:02}", s / 60, s % 60)
    }
}

/// Top right, from the top: the timestamp (always, [`crate::stamp`]), a
/// small red dot + "REC m:ss" while a video is recorded, the app message
/// (e.g. "Video saved: ...") and the FPS counter.
fn spawn_recording(mut commands: Commands) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: px(12),
                right: px(12),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::FlexEnd,
                row_gap: px(4),
                ..default()
            },
            HudTopRight,
            crate::navi_map::MapAvoid,
        ))
        .with_children(|top| {
            top.spawn(crate::stamp::stamp_bundle());
            top.spawn((
                Node {
                    display: Display::None,
                    align_items: AlignItems::Center,
                    column_gap: px(6),
                    padding: UiRect::axes(px(8), px(4)),
                    border_radius: BorderRadius::all(px(6)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.75)),
                RecRow,
            ))
            .with_children(|row| {
                row.spawn((
                    Node {
                        width: px(10),
                        height: px(10),
                        border_radius: BorderRadius::MAX,
                        ..default()
                    },
                    BackgroundColor(REC_RED),
                    RecDot,
                ));
                row.spawn((
                    Text::new(""),
                    TextFont {
                        font_size: 16.0.into(),
                        ..default()
                    },
                    TextColor(REC_RED),
                    RecText,
                ));
            });
            top.spawn((
                Node {
                    display: Display::None,
                    padding: UiRect::axes(px(8), px(4)),
                    border_radius: BorderRadius::all(px(6)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.75)),
                Text::new(""),
                TextFont {
                    font_size: 15.0.into(),
                    ..default()
                },
                TextColor(Color::WHITE),
                AppMessageText,
            ));
            // The Strava recording (spec §2.8.1): "● Strava 12:34" and its
            // notice under it.
            top.spawn((
                Node {
                    display: Display::None,
                    padding: UiRect::axes(px(8), px(4)),
                    border_radius: BorderRadius::all(px(6)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.75)),
                Text::new(""),
                TextFont {
                    font_size: 16.0.into(),
                    ..default()
                },
                TextColor(STRAVA_ORANGE),
                StravaBadge,
            ));
            top.spawn((
                Node {
                    display: Display::None,
                    padding: UiRect::axes(px(8), px(4)),
                    border_radius: BorderRadius::all(px(6)),
                    // A long notice (the stop without the Strava set-up,
                    // the upload's steps) wraps instead of squeezing the
                    // ride panel at the left into a narrow column.
                    max_width: STRAVA_NOTICE_MAX,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.75)),
                Text::new(""),
                TextFont {
                    font_size: 15.0.into(),
                    ..default()
                },
                TextColor(Color::WHITE),
                StravaNotice,
            ));
            top.spawn(crate::frame_rate::badge_bundle());
            // The network overlay (spec 6.2.1 N12), under the FPS counter.
            top.spawn(crate::net_overlay::bundle());
            // The performance graph (spec 11.4.2 Q6), under the overlay.
            crate::perf_graph::spawn(top);
            // The voice status panel (spec 7.1.13): directly under the
            // printed lines.
            crate::voice_panel::spawn(top);
            // The preview of a photo just saved, under the FPS counter.
            crate::photo_preview::spawn_card(top);
        });
}

/// The Strava badge and its notice ([`RideView::strava_s`],
/// [`RideView::strava_message`]).
#[derive(Component)]
struct StravaBadge;

#[derive(Component)]
struct StravaNotice;

const STRAVA_ORANGE: Color = Color::srgb(0.99, 0.32, 0.0);
/// The Strava notice's widest: longer ones wrap.
const STRAVA_NOTICE_MAX: Val = Val::Vw(40.0);

/// The badge's text: "● Strava 12:34".
pub fn strava_label(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 {
        format!("● Strava {}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("● Strava {}:{:02}", s / 60, s % 60)
    }
}

type StravaParts = (&'static mut Node, &'static mut Text);

fn update_strava(
    view: Res<RideView>,
    mut badge: Query<StravaParts, (With<StravaBadge>, Without<StravaNotice>)>,
    mut notice: Query<StravaParts, (With<StravaNotice>, Without<StravaBadge>)>,
) {
    let show = |node: &mut Node, text: &mut Text, s: Option<String>| {
        let display = if s.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        let s = s.unwrap_or_default();
        if text.0 != s {
            text.0 = s;
        }
    };
    if let Ok((mut n, mut t)) = badge.single_mut() {
        show(&mut n, &mut t, view.strava_s.map(strava_label));
    }
    if let Ok((mut n, mut t)) = notice.single_mut() {
        show(&mut n, &mut t, view.strava_message.clone());
    }
}

type MessageParts = (&'static mut Node, &'static mut Text);

fn update_recording(
    view: Res<RideView>,
    mut row: Query<&mut Node, (With<RecRow>, Without<AppMessageText>)>,
    mut dot: Query<&mut Visibility, With<RecDot>>,
    mut rec_text: Query<&mut Text, (With<RecText>, Without<AppMessageText>)>,
    mut message: Query<MessageParts, (With<AppMessageText>, Without<RecRow>)>,
) {
    let want_row = if view.recording_s.is_some() {
        Display::Flex
    } else {
        Display::None
    };
    if let Ok(mut node) = row.single_mut()
        && node.display != want_row
    {
        node.display = want_row;
    }
    if let Some(rec) = view.recording_s {
        // The dot blinks: on for the first 0.6 s of every second.
        let on = rec.rem_euclid(1.0) < 0.6;
        if let Ok(mut vis) = dot.single_mut() {
            vis.set_if_neq(if on {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            });
        }
        if let Ok(mut text) = rec_text.single_mut() {
            let label = recording_label(rec);
            if text.0 != label {
                text.0 = label;
            }
        }
    }
    if let Ok((mut node, mut text)) = message.single_mut() {
        let msg = view.app_message.clone().unwrap_or_default();
        let display = if msg.is_empty() {
            Display::None
        } else {
            Display::Flex
        };
        if node.display != display {
            node.display = display;
        }
        if text.0 != msg {
            text.0 = msg;
        }
    }
}

/// The GPS line: "47.12345° N  9.53210° E  812 m" (5 decimals ≈ 1 m).
pub fn gps_line(lat: f64, lon: f64, altitude_m: f64, units: Units) -> String {
    fn coord(v: f64, pos: char, neg: char) -> String {
        // Round first, so a value that rounds to zero shows no "S" / "W".
        let r = (v * 1e5).round() / 1e5;
        let h = if r < 0.0 { neg } else { pos };
        format!("{:.5}° {h}", r.abs())
    }
    format!(
        "{}  {}  {}",
        coord(lat, 'N', 'S'),
        coord(lon, 'E', 'W'),
        units.height_text(altitude_m)
    )
}

/// Shows the GPS line while the position is known (not on test routes) and
/// the line is on ([`ShowGps`]). A phone's compact HUD leaves it out (spec
/// 3.2 *GPS position*): it is wider than the narrow profile above it and
/// would reach under the junction's arrows; there it shows only with the
/// HUD details ([`HudDetails`]).
#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
fn update_gps(
    view: Res<RideView>,
    units: Res<Units>,
    show: Res<ShowGps>,
    details: Option<Res<HudDetails>>,
    layout: Option<Res<crate::hud_fit::HudLayout>>,
    mut shown: ResMut<HudGpsLine>,
    mut boxes: Query<&mut Node, With<HudGps>>,
    mut texts: Query<&mut Text, With<HudGpsText>>,
) {
    let (Ok(mut node), Ok(mut text)) = (boxes.single_mut(), texts.single_mut()) else {
        return;
    };
    let room = !layout.is_some_and(|l| l.compact) || details.is_some_and(|d| d.0);
    let line = view
        .position
        .filter(|_| show.0 && room)
        .map(|(lat, lon, alt)| gps_line(lat, lon, alt, *units));
    let display = if line.is_some() {
        Display::Flex
    } else {
        Display::None
    };
    if node.display != display {
        node.display = display;
    }
    if let Some(line) = &line
        && text.0 != *line
    {
        text.0.clone_from(line);
    }
    if shown.0 != line {
        shown.0 = line;
    }
}

/// Font size of the small HUD lines; their glyphs (the monospaced UI font,
/// [`crate::font`]) are about 0.6 of it wide.
const SMALL_FONT: f32 = 15.0;
const SMALL_CHAR_W: f32 = SMALL_FONT * 0.6;

/// Breaks each line of `text` that is longer than `max_chars` at its
/// " | " separators (then at ", ", then between words), greedily, so the
/// HUD stays inside its panel; a word longer than `max_chars` is cut.
/// Continuation lines start with no separator. Every line of the result
/// fits, so Bevy never wraps it again (bug 2026-11-17: a line Bevy
/// wrapped by itself ran below the panel's bottom edge).
pub fn wrap_hud_lines(text: &str, max_chars: usize) -> String {
    wrap_with(text, max_chars, &[" | ", ", "])
}

/// The main line broken between its fields (three spaces apart), then
/// between words, at `max_chars`.
pub fn wrap_main_line(text: &str, max_chars: usize) -> String {
    wrap_with(text, max_chars, &["   "])
}

fn len(s: &str) -> usize {
    s.chars().count()
}

/// Joins the pieces of `line` split at `sep` greedily into lines of at
/// most `max` characters (a longer piece stays whole).
fn join_greedy(line: &str, sep: &str, max: usize, out: &mut Vec<String>) {
    let mut cur = String::new();
    for piece in line.split(sep) {
        if !cur.is_empty() && len(&cur) + len(sep) + len(piece) > max {
            out.push(std::mem::take(&mut cur));
        }
        if cur.is_empty() {
            cur.push_str(piece);
        } else {
            cur.push_str(sep);
            cur.push_str(piece);
        }
    }
    out.push(cur);
}

/// `line` in lines of at most `max` characters: split at the first of
/// `seps`, the pieces still too long at the next, at last between words
/// and inside a too long word.
fn wrap_piece(line: &str, max: usize, seps: &[&str], out: &mut Vec<String>) {
    if len(line) <= max {
        out.push(line.to_string());
        return;
    }
    let mut parts = Vec::new();
    match seps.split_first() {
        Some((sep, rest)) => {
            join_greedy(line, sep, max, &mut parts);
            for part in parts {
                wrap_piece(&part, max, rest, out);
            }
        }
        None => {
            join_greedy(line.trim(), " ", max, &mut parts);
            for part in parts {
                let chars: Vec<char> = part.chars().collect();
                out.extend(chars.chunks(max).map(|c| c.iter().collect::<String>()));
            }
        }
    }
}

fn wrap_with(text: &str, max_chars: usize, seps: &[&str]) -> String {
    let max = max_chars.max(1);
    let mut out = Vec::new();
    for line in text.lines() {
        wrap_piece(line, max, seps, &mut out);
    }
    out.join("\n")
}

/// Characters of the small HUD font that fit in a window `width` logical
/// pixels wide (panel margins and padding taken off) – before the panel's
/// own width is known ([`TopPanelWidth`]).
fn small_chars_for(width: f32) -> usize {
    ((width * 0.94 - 2.0 * 10.0 - 4.0) / SMALL_CHAR_W).max(10.0) as usize
}

/// Font size of the big HUD line.
const BIG_FONT: f32 = 26.0;
/// The top panel's padding (px).
pub(crate) const PANEL_PAD: f32 = 10.0;
/// Bevy's line height (of the font size).
const LINE_HEIGHT: f32 = 1.2;

/// Characters of a monospaced line of `font` px that fit in the top panel
/// `panel_px` wide (its padding taken off, one character to spare).
pub fn panel_chars(panel_px: f32, font: f32) -> usize {
    (((panel_px - 2.0 * PANEL_PAD) / (font * 0.6)).floor() as usize)
        .saturating_sub(1)
        .max(10)
}

/// The top panel's text broken for a panel `panel_px` wide (UI px): the
/// big line and the small lines, each line inside the panel.
pub fn top_panel_text(panel_px: f32, big: &str, small: &str) -> (String, String) {
    (
        wrap_main_line(big, panel_chars(panel_px, BIG_FONT)),
        wrap_hud_lines(small, panel_chars(panel_px, SMALL_FONT)),
    )
}

/// The top panel's height (UI px) with these (broken) lines: it grows with
/// them (Bevy lays them out at [`LINE_HEIGHT`]).
pub fn top_panel_height(big: &str, small: &str) -> f32 {
    let lines = |t: &str| t.lines().count().max(1) as f32;
    2.0 * PANEL_PAD
        + lines(big) * BIG_FONT * LINE_HEIGHT
        + 4.0
        + lines(small) * SMALL_FONT * LINE_HEIGHT
}

/// The width the top panel may take now (UI px; [`fit_top_panel`]), 0
/// before the first layout.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq)]
pub struct TopPanelWidth(pub f32);

/// The width the flight's small lines (the keys) may take while the
/// inspection panel stands at the right (UI px; `None`: the top panel's).
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq)]
pub struct FlightKeysWidth(pub Option<f32>);

/// [`FlightKeysWidth`] in a UI `ui_px` wide: the top panel then stands at
/// the left margin and its keys wrap before the inspection panel.
fn flight_keys_width(ui_px: f32) -> f32 {
    crate::inspect_hud::room_beside_panel(ui_px, TOP_MARGIN_PX).max(200.0)
}

/// The compass point of a heading (degrees, 0 = north).
pub fn compass(deg: f64) -> &'static str {
    const POINTS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    POINTS[((deg.rem_euclid(360.0) + 22.5) / 45.0) as usize % 8]
}

/// "riders: 4", with how many of them fly in god mode (spec §14 Phase
/// 13E: who flies is seen at a glance): "riders: 4 (1 flying)".
pub fn riders_count(view: &RideView) -> String {
    let flying = view.unicorns.len();
    if flying == 0 {
        format!("riders: {}", view.riders.len())
    } else {
        format!("riders: {} ({flying} flying)", view.riders.len())
    }
}

/// The flight panel's line (god mode, spec §14 Phase 13D): altitude above
/// sea level and above the ground, speed, the wheel's speed factor and
/// the heading.
pub fn flight_line(f: &crate::FlightView, units: Units) -> String {
    let (speed, unit) = units.speed(mps_to_kmh(f.speed_mps));
    let heading = ocw_sim::god::heading_deg(f.yaw);
    format!(
        "{}  {}  ({} above ground)   {speed:.0} {unit}   x{:.2}   {heading:03.0}° {}",
        if f.leaving { "Landing" } else { "Flying" },
        units.height_text(f.pos[1]),
        units.height_text(f.height_m.max(0.0)),
        f.scale,
        compass(heading)
    )
}

/// The main line with the weather (spec §14 Phase 9, S4): its summary and
/// the wind relative to the rider (S6, "↓ headwind 18 km/h").
pub fn weather_hud(line: &str, w: &crate::weather::WeatherView) -> String {
    match w.wind_hud() {
        Some(wind) => format!("{line}   {}   {wind}", w.summary),
        None => format!("{line}   {}", w.summary),
    }
}

/// The compact HUD's line of conditions (a phone, spec 3.2 *Phone
/// layout*): the weather's summary, the wind's arrow and speed, the clock
/// of the place – "clear 18 °C   ↙ 6 km/h   ◐ 16:45" ("" without them).
pub fn compact_conditions(view: &RideView) -> String {
    let mut parts = Vec::new();
    if let Some(w) = &view.weather {
        parts.push(w.summary.clone());
        parts.extend(w.wind_short());
    }
    if let Some(s) = &view.sky {
        parts.push(s.hud.clone());
    }
    parts.retain(|p| !p.is_empty());
    parts.join("   ")
}

/// " | Weather: MET Norway, CC BY 4.0" while the weather is real (spec
/// §14 Phase 9, S7: the provider's credit stays on screen), and " | Live
/// traffic: Fuente: DGT" while live road events apply (18E T13), else "".
pub fn attribution_suffix(view: &RideView) -> String {
    let weather = view
        .weather
        .as_ref()
        .and_then(|w| w.attribution.as_deref())
        .map(|a| format!(" | {a}"))
        .unwrap_or_default();
    // The live road events' credit while they apply (spec 18E T13, CC BY).
    let road = view
        .live_road_credit
        .as_deref()
        .filter(|a| !a.is_empty())
        .map(|a| format!(" | Live traffic: {a}"))
        .unwrap_or_default();
    format!("{weather}{road}")
}

fn format_time(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

/// What the key help shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HelpLine {
    /// Nothing.
    #[default]
    None,
    /// The one short line of a ride's first seconds ([`RideKeys::short`]).
    Short,
    /// Every key (F1 or "?").
    Full,
}

/// The key help under the status line (spec 3.2 *The status line*, H1):
/// one short line for the first [`KeyHelp::FIRST_S`] seconds of a ride,
/// every key on F1 or "?" (which also hide them again).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct KeyHelp {
    started: Option<f64>,
    last_elapsed: f64,
    pinned: bool,
    /// The ride is not in sight yet – the start cover or the workshop lies
    /// over it (`ocw_ui::start_cover`): the first seconds have not begun.
    pub held: bool,
    /// Shown now.
    pub shown: HelpLine,
}

impl KeyHelp {
    /// How long the short line shows at a ride's start (s).
    pub const FIRST_S: f64 = 8.0;

    /// The help at `now` (s): `riding` while the own rider rides,
    /// `elapsed` the ride's time (a restart shows the short line again).
    pub fn update(&mut self, now: f64, riding: bool, elapsed: f64) -> HelpLine {
        let first = |s: Option<f64>| s.is_some_and(|s| now - s < Self::FIRST_S);
        if !riding {
            self.started = None;
        } else if self.started.is_none()
            || elapsed + 1.0 < self.last_elapsed
            || (self.held && first(self.started))
        {
            self.started = Some(now);
        }
        self.last_elapsed = elapsed;
        self.shown = if self.pinned {
            HelpLine::Full
        } else if first(self.started) {
            HelpLine::Short
        } else {
            HelpLine::None
        };
        self.shown
    }

    /// F1 or "?": shows every key until pressed again (also from the short
    /// line), or hides them – then the short line does not come back
    /// before the next ride.
    pub fn toggle(&mut self) {
        self.pinned = !self.pinned;
        if self.pinned {
            self.shown = HelpLine::Full;
        } else {
            self.shown = HelpLine::None;
            self.started = self.started.map(|_| f64::NEG_INFINITY);
        }
    }
}

/// Whether the HUD's details show (console `hud.details`, setting
/// `display.hud_details`, off; spec 3.2 *The status line*): the devices'
/// and the trainer's line with the difficulty and, on a lean grid ride,
/// the road blocks; the capture timestamp – debug aids that
/// left the top of the HUD with the status line (H1; the trainer line
/// gets a navi field in H2).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HudDetails(pub bool);

/// A made-up credit line in the top panel (`dev.hud_credit TEXT`, tests and
/// pictures: a real one needs a weather provider's data).
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct FakeCredit(pub Option<String>);

/// F1 and "?" toggle the key help (not while the console or the menu is
/// open).
fn key_help_keys(
    keys: Option<Res<ButtonInput<KeyCode>>>,
    mut typed: MessageReader<bevy::input::keyboard::KeyboardInput>,
    console: Option<Res<crate::console::ConsoleState>>,
    menu: Option<Res<crate::menu::MenuView>>,
    mut help: ResMut<KeyHelp>,
) {
    // Every message is read (none left for the next frame).
    let question = typed
        .read()
        .filter(|k| {
            k.state.is_pressed()
                && !k.repeat
                && matches!(&k.logical_key, bevy::input::keyboard::Key::Character(c) if c.as_str() == "?")
        })
        .count()
        > 0;
    if console.is_some_and(|c| c.is_open()) || menu.is_some_and(|m| m.open) {
        return;
    }
    if question || keys.is_some_and(|k| k.just_pressed(KeyCode::F1)) {
        help.toggle();
    }
}

/// The small lines under the status line: the keys while the help shows,
/// a grid ride's road blocks with the HUD details (debug; the devices'
/// and trainer's line is the navi's Status screen's *Device* field since
/// spec 3.2 H2), the providers' credits (always).
pub fn small_lines(view: &RideView, keys: Option<String>, details: bool, _compact: bool) -> String {
    let mut lines: Vec<String> = Vec::new();
    if let Some(k) = keys {
        lines.push(k);
    }
    if details && let Some(b) = view.road_blocks.as_deref().filter(|b| !b.is_empty()) {
        lines.push(b.to_string());
    }
    let credit = attribution_suffix(view);
    if let Some(c) = credit.strip_prefix(" | ") {
        lines.push(c.to_string());
    }
    lines.join("\n")
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)] // a Bevy system: one parameter per resource
fn update_hud(
    view: Res<RideView>,
    time: Res<Time>,
    units: Res<Units>,
    app_keys: Res<AppKeys>,
    ride_keys: Option<Res<RideKeys>>,
    (panel, keys_width): (Res<TopPanelWidth>, Option<Res<FlightKeysWidth>>),
    layout: Option<Res<crate::hud_fit::HudLayout>>,
    touch: Option<Res<crate::touch_hud::TouchHud>>,
    details: Option<Res<HudDetails>>,
    help: Option<ResMut<KeyHelp>>,
    fake_credit: Option<Res<FakeCredit>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    mut big: Query<(&mut Text, &mut Node), (With<HudText>, Without<HudSmallText>)>,
    mut small: Query<(&mut Text, &mut Node), (With<HudSmallText>, Without<HudText>)>,
) {
    let compact = layout.is_some_and(|l| l.compact);
    // The keys are left out while the rider steers by touch and on a phone
    // without a keyboard in use (a key brings them back).
    let key_hints = touch.is_none_or(|t| t.key_hints());
    let details = details.is_some_and(|d| d.0);
    let (Ok((mut big, mut big_node)), Ok((mut small, mut small_node))) =
        (big.single_mut(), small.single_mut())
    else {
        return;
    };
    let riding = view.flight.is_none() && view.local().is_some();
    let help = help.map_or(HelpLine::None, |mut h| {
        h.update(time.elapsed_secs_f64(), riding, view.elapsed_s)
    });
    // God mode (spec §14 Phase 13D): a compact flight panel instead of the
    // bike computer.
    if let Some(f) = &view.flight {
        let line = flight_line(f, *units);
        let line = match &view.weather {
            Some(w) => weather_hud(&line, w),
            None => line,
        };
        let line = match &view.sky {
            Some(s) => format!("{line}   {}", s.hud),
            None => line,
        };
        // The ride's distance and climbing stay in sight while flying
        // (spec 3.2 *Climbing next to the distance*; the navigation map
        // shows in flight too).
        let ridden = view
            .local()
            .map(|l| {
                format!(
                    " | {}",
                    ridden_text(l.state.distance, view.climbing_m, *units)
                )
            })
            .unwrap_or_default();
        // The rider's watts, with the keys' part (spec 3.2 *The rider's
        // watts in flight*).
        let rider = match f.rider.as_str() {
            "" => String::new(),
            r => format!(" | {r}"),
        };
        let mut lines = format!(
            "{}{ridden}{rider}{} | {}",
            format_time(view.elapsed_s),
            attribution_suffix(&view),
            f.keys
        );
        if details && !view.status.is_empty() {
            lines.push('\n');
            lines.push_str(&view.status);
        }
        let width = panel_px(&panel, &windows);
        let (line, wide) = panel_text(width, &line, &lines);
        let lines = match keys_width.and_then(|k| k.0) {
            Some(k) => panel_text(Ok(width.unwrap_or(k).min(k)), "", &lines).1,
            None => wide,
        };
        set_text(&mut big, &mut big_node, &line);
        set_text(&mut small, &mut small_node, &lines);
        return;
    }
    if view.local().is_none() {
        set_text(&mut big, &mut big_node, "Connecting...");
        set_text(&mut small, &mut small_node, "");
        return;
    }
    // Riding: the status line shows (`crate::status_line`).
    set_text(&mut big, &mut big_node, "");
    let default_keys = RideKeys::default();
    let rk = ride_keys.as_deref().unwrap_or(&default_keys);
    let keys = if view.wild {
        rk.plain.as_str()
    } else if view.route_status.is_some() {
        rk.route.as_str()
    } else if view.free_ride {
        rk.free.as_str()
    } else {
        rk.plain.as_str()
    };
    let keys = match help {
        _ if !key_hints => None,
        HelpLine::None => None,
        // A pad is the active device: its camera line (spec 3.2.6 C4).
        _ if rk.pad_active => Some(rk.pad.clone()),
        HelpLine::Short => Some(rk.short.clone()),
        HelpLine::Full => Some(format!("{keys} | {} | F1: keys", app_keys.0)),
    };
    let mut lines = small_lines(&view, keys, details, compact);
    if let Some(c) = fake_credit.as_deref().and_then(|c| c.0.as_deref()) {
        if !lines.is_empty() {
            lines.push('\n');
        }
        lines.push_str(c);
    }
    let (_, lines) = panel_text(panel_px(&panel, &windows), "", &lines);
    set_text(&mut small, &mut small_node, &lines);
}

/// Writes a text of the top panel, hiding it while empty.
fn set_text(text: &mut Text, node: &mut Node, line: &str) {
    if text.0 != line {
        text.0 = line.to_string();
    }
    let want = if line.is_empty() {
        Display::None
    } else {
        Display::Flex
    };
    if node.display != want {
        node.display = want;
    }
}

/// The top panel's width now (UI px): as [`fit_top_panel`] set it
/// (`Ok`), or before the first layout only the window's width (`Err`).
fn panel_px(
    panel: &TopPanelWidth,
    windows: &Query<&Window, With<bevy::window::PrimaryWindow>>,
) -> Result<f32, f32> {
    if panel.0 > 0.0 {
        Ok(panel.0)
    } else {
        Err(windows.single().map_or(1280.0, |w| w.width()))
    }
}

/// The big and the small lines broken for the panel.
fn panel_text(width: Result<f32, f32>, big: &str, small: &str) -> (String, String) {
    match width {
        Ok(px) => top_panel_text(px, big, small),
        Err(window) => (
            big.to_string(),
            wrap_hud_lines(small, small_chars_for(window)),
        ),
    }
}

/// Test helpers for the other HUD modules (the navigation map's fit).
#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;

    /// The top-right column's width (UI px) the tests use: the FPS
    /// counter's line (14 px font, padding 8).
    pub(crate) const COLUMN_PX: f32 = 25.0 * 14.0 * 0.6 + 16.0;

    /// The top panel's width and its bottom edge (UI px) in a window `w`
    /// UI px wide with the status line (spec 3.2 *The status line*): the
    /// longest line, the route ride's keys (the first 15 s) and a long
    /// device status (the HUD details).
    ///
    /// The width is the whole room from the left margin (the centred panel
    /// lies inside it); the height is the one of the centred panel's
    /// width ([`top_panel_width`]).
    pub(crate) fn tall_top_panel(w: f32) -> (f32, f32) {
        let room = top_panel_max_px(w, COLUMN_PX, 1.0).min(w * 0.94);
        let panel = top_panel_width(w, room, longest_row());
        let small = format!(
            "{ROUTE_KEYS} | {DESKTOP_KEYS} | F1: keys\nVirtual trainer 200 W (no Web Bluetooth here) | trainer SIM +1.9 % (difficulty 50 %) | autodrive | gravel\nWeather: MET Norway, CC BY 4.0"
        );
        (
            room,
            TOP_MARGIN_PX + status_panel_height(panel, false, &small),
        )
    }

    /// The same for an everyday ride: the status line, no keys, no
    /// details.
    pub(crate) fn typical_top_panel(w: f32) -> (f32, f32) {
        let room = top_panel_max_px(w, COLUMN_PX, 1.0).min(w * 0.94);
        let panel = top_panel_width(w, room, longest_row());
        (room, TOP_MARGIN_PX + status_panel_height(panel, false, ""))
    }

    /// The longest desktop status line's row with the padding (UI px).
    pub(crate) fn longest_row() -> f32 {
        use crate::status_line::{Field, row_width, tests::longest};
        row_width(&longest(false), &Field::DESKTOP) + 2.0 * PANEL_PAD
    }

    /// The panel's height (UI px) `panel` UI px wide with the longest
    /// status line (`mobile`: the phone's rows) and the small lines `small`
    /// (broken for the panel). The damage details are on the navi's
    /// Status screen since spec 3.2 H2.
    pub(crate) fn status_panel_height(panel: f32, mobile: bool, small: &str) -> f32 {
        use crate::status_line::{rows, rows_height, tests::longest};
        let inner = panel - 2.0 * PANEL_PAD;
        let line = longest(mobile);
        let r = rows(&line, mobile, inner);
        let (_, sm) = top_panel_text(panel, "", small);
        let small_h = if sm.is_empty() {
            0.0
        } else {
            4.0 + sm.lines().count() as f32 * SMALL_FONT * LINE_HEIGHT
        };
        2.0 * PANEL_PAD + rows_height(&line, &r, inner) + small_h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression (HUD at 150 %, `access-hud`): the top-left panel ran into
    /// the FPS counter. For HUD sizes 100 – 200 %, window widths and
    /// top-right columns of any width the panel ends a margin left of the
    /// column (in physical pixels).
    #[test]
    fn the_top_panel_stays_clear_of_the_top_right_column() {
        for window in [1280.0f32, 1920.0, 2560.0] {
            for scale in [1.0f32, 1.25, 1.5, 1.75, 2.0] {
                let inv = 1.0 / scale;
                for right_logical in [120.0f32, 230.0, 320.0] {
                    let right = right_logical * scale;
                    let max = top_panel_max_px(window, right, inv);
                    let panel_end = (TOP_MARGIN_PX + max) * scale;
                    let column_start = window - TOP_MARGIN_PX * scale - right;
                    if max > TOP_PANEL_MIN_PX {
                        assert!(
                            panel_end + TOP_MARGIN_PX * scale <= column_start + 0.01,
                            "{window} px, {scale}x, column {right}: {panel_end} > {column_start}"
                        );
                    }
                }
            }
        }
        // The case of the picture: 2560 px at 150 %, a 345 px column.
        assert!((top_panel_max_px(2560.0, 345.0, 1.0 / 1.5) - 1440.67).abs() < 0.01);
        // Never narrower than its minimum (the text wraps).
        assert_eq!(top_panel_max_px(400.0, 380.0, 1.0), TOP_PANEL_MIN_PX);
    }

    /// The page's log is open (its buttons stand on from the console
    /// button in the button row): the bike computer of a phone held
    /// sideways, and the top-right column of an upright one, make room
    /// below the row; the row itself stays where it was before and after.
    #[test]
    fn the_hud_makes_room_for_the_log_buttons_and_the_row_stays() {
        use crate::touch_hud::{CornerButton, corner_row, log_strip};
        let hit = |a: Rect, b: Rect| !a.intersect(b).is_empty();
        for (w, h) in [
            (320.0f32, 568.0f32),
            (360.0, 640.0),
            (375.0, 667.0),
            (390.0, 844.0),
            (402.0, 874.0),
            (430.0, 932.0),
        ] {
            for sideways in [false, true] {
                for (size, left_handed) in [0.75f32, 1.0, 1.5]
                    .into_iter()
                    .flat_map(|s| [(s, false), (s, true)])
                {
                    let css = if sideways {
                        Vec2::new(h, w)
                    } else {
                        Vec2::new(w, h)
                    };
                    let l = crate::hud_fit::HudLayout::of(css, size);
                    let (ui, k) = (l.ui_px, l.ui_scale(size));
                    let case = format!("{css} HUD {size} left-handed {left_handed}");
                    // The two rows of a phone's status line.
                    let pw = if l.narrow {
                        ui.x - 2.0 * TOP_MARGIN_PX
                    } else {
                        500.0f32.min(ui.x * 0.94)
                    };
                    let left = top_panel_left(ui.x, pw, ui.x - 2.0 * TOP_MARGIN_PX);
                    let panel = Rect::new(left, TOP_MARGIN_PX, left + pw, TOP_MARGIN_PX + 85.0);
                    let col_top = if l.narrow {
                        column_top_below(85.0)
                    } else {
                        TOP_MARGIN_PX
                    };
                    let column =
                        Rect::new(ui.x - 72.0, col_top, ui.x - TOP_MARGIN_PX, col_top + 20.0);
                    let home = if l.narrow { column } else { panel };
                    let avoid = |r: Rect| if l.narrow { [panel, r] } else { [r, r] };
                    let row = corner_row(ui, k, &avoid(home), left_handed, true);
                    for (b, r) in &row {
                        assert!(!hit(*r, panel) && !hit(*r, home), "{case}: {b:?}");
                    }
                    let console = row[2].1;
                    assert_eq!(row[2].0, CornerButton::Console);
                    let strip = log_strip(console, k, left_handed);
                    let Some(top) = below_log_buttons(home, console, k, left_handed) else {
                        assert!(!hit(strip, home), "{case}");
                        continue;
                    };
                    let moved = Rect::new(home.min.x, top, home.max.x, top + home.height());
                    // Clear of the whole line, not only of the buttons.
                    assert!(moved.min.y >= console.max.y + 5.9, "{case}: {moved:?}");
                    assert!(!hit(strip, moved), "{case}");
                    assert_eq!(
                        corner_row(ui, k, &avoid(moved), left_handed, true),
                        row,
                        "{case}: the row must not move"
                    );
                }
            }
        }
        // The user's phone held sideways: the bike computer does move.
        let l = crate::hud_fit::HudLayout::of(Vec2::new(874.0, 402.0), 1.0);
        let left = top_panel_left(l.ui_px.x, 500.0, l.ui_px.x - 24.0);
        let home = Rect::new(left, 12.0, left + 500.0, 97.0);
        let row = corner_row(l.ui_px, l.fit, &[home], false, true);
        assert_eq!(below_log_buttons(home, row[2].1, l.fit, false), Some(86.0));
        assert_eq!(
            below_log_buttons(Rect::default(), row[2].1, l.fit, false),
            None,
            "nothing there (an empty column)"
        );
    }

    /// The status line stands centred at the top (H1, 2026-12-21): its
    /// centre within 2 px of the window's at 1600, 1920 and 2560 px, its
    /// right edge still a margin left of the top-right column; where the
    /// column leaves too little room the panel moves left just enough.
    #[test]
    fn the_top_panel_is_centred_and_clear_of_the_column() {
        use tests_support::{COLUMN_PX, longest_row};
        for w in [1600.0f32, 1920.0, 2560.0] {
            let room = top_panel_max_px(w, COLUMN_PX, 1.0).min(w * 0.94).floor();
            let max = top_panel_width(w, room, 0.0);
            assert!(max < room && max >= 0.8 * room, "{w}: {max} of {room}");
            let column = w - TOP_MARGIN_PX - COLUMN_PX;
            for pw in [300.0f32, 700.0, 1100.0, max] {
                let pw = pw.min(max);
                assert_eq!(top_panel_width(w, room, pw), max, "{w}, {pw}");
                let left = top_panel_left(w, pw, room);
                let mid = left + pw / 2.0;
                assert!((mid - w / 2.0).abs() <= 2.0, "{w}, {pw}: centre {mid}");
                assert!(left + pw + TOP_MARGIN_PX <= column + 0.01, "{w}, {pw}");
            }
            // A line wider than the centred room: as wide as it needs,
            // shifted left just enough, still clear of the column.
            let long = longest_row();
            let pw = top_panel_width(w, room, long);
            let want = if long > max {
                long.ceil().min(room)
            } else {
                max
            };
            assert_eq!(pw, want, "{w}");
            let left = top_panel_left(w, pw, room);
            assert!(left + pw + TOP_MARGIN_PX <= column + 0.01, "{w}");
            assert!(left >= TOP_MARGIN_PX, "{w}");
        }
        // 1280 px: the whole room (two rows, not three); a short line
        // still stands centred, a full one starts at the margin.
        let room = top_panel_max_px(1280.0, COLUMN_PX, 1.0).floor();
        assert_eq!(top_panel_width(1280.0, room, 0.0), room);
        assert_eq!(top_panel_left(1280.0, 600.0, room), 340.0);
        assert_eq!(top_panel_left(1280.0, room, room), TOP_MARGIN_PX);
        // A wide column: the panel keeps the whole room and shifts left.
        let room = top_panel_max_px(1280.0, 700.0, 1.0);
        assert_eq!(top_panel_width(1280.0, room, 0.0), room);
        assert_eq!(top_panel_left(1280.0, room, room), TOP_MARGIN_PX);
        let left = top_panel_left(1280.0, 400.0, room);
        assert!(left + 400.0 <= TOP_MARGIN_PX + room && left < 440.0);
        // A phone: centred between the margins.
        assert_eq!(top_panel_left(430.0, 300.0, 406.0), 65.0);
        assert_eq!(top_panel_left(430.0, 406.0, 406.0), TOP_MARGIN_PX);
    }
    use ocw_world::Route;

    /// Spec §14 Phase 9, S6: the HUD shows the wind relative to the rider
    /// next to the weather, in glyphs the HUD font has.
    #[test]
    fn the_hud_shows_the_wind_relative_to_the_rider() {
        let mut w = crate::weather::tests::view_of("windy");
        let line = weather_hud("250 W", &w);
        assert_eq!(line, format!("250 W   {}", w.summary), "no rider: no arrow");
        w.rider_wind = Some(ocw_weather::RelativeWind {
            head_mps: 5.0,
            cross_mps: 0.0,
        });
        let line = weather_hud("250 W", &w);
        assert!(line.ends_with("↓ headwind 18 km/h"), "{line}");
        w.rider_wind = Some(ocw_weather::RelativeWind {
            head_mps: -3.0,
            cross_mps: 3.0,
        });
        // From behind on the left: blowing ahead to the right.
        let line = weather_hud("", &w);
        assert!(
            line.ends_with("↗ crosswind from the left 15 km/h"),
            "{line}"
        );
        w.rider_wind = Some(ocw_weather::RelativeWind::default());
        assert_eq!(weather_hud("x", &w), format!("x   {}", w.summary));
        for arrow in "↑↗→↘↓↙←↖·".chars() {
            assert!(crate::font::covers(&arrow.to_string()), "{arrow}");
        }
    }

    #[test]
    fn recording_label_format() {
        assert_eq!(recording_label(0.0), "REC 0:00");
        assert_eq!(recording_label(12.7), "REC 0:12");
        assert_eq!(recording_label(605.0), "REC 10:05");
        assert_eq!(recording_label(3725.0), "REC 1:02:05");
        assert_eq!(recording_label(-3.0), "REC 0:00");
    }

    fn rec_app() -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(RideView::new(Route::test_loop()))
            .add_systems(Startup, spawn_recording)
            .add_systems(Update, update_recording);
        app.update();
        app
    }

    /// The Strava badge (spec §2.8.1) shows while recording, with its
    /// notice under it.
    #[test]
    fn the_strava_badge_follows_the_view() {
        let mut app = rec_app();
        app.add_systems(Update, update_strava);
        let state = |app: &mut App| {
            let w = app.world_mut();
            let (n, t) = w
                .query_filtered::<(&Node, &Text), With<StravaBadge>>()
                .single(w)
                .unwrap();
            let badge = (n.display, t.0.clone());
            let (n, t) = w
                .query_filtered::<(&Node, &Text), With<StravaNotice>>()
                .single(w)
                .unwrap();
            (badge, (n.display, t.0.clone()))
        };
        app.update();
        assert_eq!(state(&mut app).0.0, Display::None);
        // Regression (2026-11-18): the long stop notice without the
        // Strava set-up squeezed the ride panel into a narrow column; it
        // wraps at its widest instead.
        {
            let w = app.world_mut();
            let n = w
                .query_filtered::<&Node, With<StravaNotice>>()
                .single(w)
                .unwrap();
            assert_eq!(n.max_width, STRAVA_NOTICE_MAX);
        }
        {
            let mut v = app.world_mut().resource_mut::<RideView>();
            v.strava_s = Some(754.0);
            v.strava_message = Some("Strava recording started".into());
        }
        app.update();
        let (badge, notice) = state(&mut app);
        assert_eq!(badge, (Display::Flex, "● Strava 12:34".into()));
        assert_eq!(notice, (Display::Flex, "Strava recording started".into()));
        assert_eq!(strava_label(3725.0), "● Strava 1:02:05");
    }

    fn rec_state(app: &mut App) -> (Display, String, Display, String) {
        let w = app.world_mut();
        let row = w
            .query_filtered::<&Node, With<RecRow>>()
            .single(w)
            .unwrap()
            .display;
        let text = w
            .query_filtered::<&Text, With<RecText>>()
            .single(w)
            .unwrap()
            .0
            .clone();
        let (node, msg) = w
            .query_filtered::<(&Node, &Text), With<AppMessageText>>()
            .single(w)
            .unwrap();
        (row, text, node.display, msg.0.clone())
    }

    #[test]
    fn rec_indicator_follows_the_view() {
        let mut app = rec_app();
        assert_eq!(rec_state(&mut app).0, Display::None);
        assert_eq!(rec_state(&mut app).2, Display::None);

        app.world_mut().resource_mut::<RideView>().recording_s = Some(12.3);
        app.update();
        let (row, text, msg_display, _) = rec_state(&mut app);
        assert_eq!(row, Display::Flex);
        assert_eq!(text, "REC 0:12");
        assert_eq!(msg_display, Display::None);

        let mut view = app.world_mut().resource_mut::<RideView>();
        view.recording_s = None;
        view.app_message = Some("Video saved: a.mp4".into());
        app.update();
        let (row, _, msg_display, msg) = rec_state(&mut app);
        assert_eq!(row, Display::None);
        assert_eq!(msg_display, Display::Flex);
        assert_eq!(msg, "Video saved: a.mp4");
    }

    #[test]
    fn the_riders_count_says_who_flies() {
        let mut v = RideView::new(ocw_world::Route::test_loop());
        assert_eq!(riders_count(&v), "riders: 0");
        v.unicorns.push(crate::UnicornView {
            id: ocw_core::RiderId(2),
            name: "Ada".into(),
            is_local: false,
            pos: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            speed_mps: 0.0,
            climb_mps: 0.0,
            turn_rate: 0.0,
            accel: 0.0,
            age_s: 1.0,
            landing: false,
            colour: ocw_core::Rgb(0),
        });
        assert_eq!(riders_count(&v), "riders: 0 (1 flying)");
    }

    #[test]
    fn the_flight_panel_shows_altitude_speed_factor_and_heading() {
        let f = crate::FlightView {
            pos: [0.0, 1234.4, 0.0],
            yaw: -std::f64::consts::FRAC_PI_2,
            speed_mps: 100.0,
            height_m: 380.0,
            scale: 2.0,
            ..Default::default()
        };
        let line = flight_line(&f, Units::Metric);
        assert!(
            line.starts_with("Flying  1234 m  (380 m above ground)"),
            "{line}"
        );
        assert!(
            line.contains("360 km/h") && line.contains("x2.00"),
            "{line}"
        );
        // Yaw −90°: turned right from north, flying east.
        assert!(line.ends_with("090° E"), "{line}");
        assert_eq!(compass(359.0), "N");
        assert_eq!(compass(225.0), "SW");
    }

    #[test]
    fn time_format() {
        assert_eq!(super::format_time(3725.0), "1:02:05");
    }

    /// Spec 3.2 *Climbing next to the distance*: the climbing next to the
    /// distance in the unit setting's units, rounded like the FIT file's
    /// total ascent, in one field of the place line.
    #[test]
    fn the_climbing_stands_next_to_the_distance() {
        assert_eq!(
            ridden_text(12_340.0, Some(1234.4), Units::Metric),
            "12.34 km ↑ 1234 m"
        );
        assert_eq!(ridden_text(12_340.0, None, Units::Metric), "12.34 km");
        assert_eq!(
            ridden_text(METRES_PER_MILE * 7.67, Some(1234.2), Units::Imperial),
            "7.67 mi ↑ 4049 ft"
        );
        assert_eq!(ridden_text(0.0, Some(-0.2), Units::Metric), "0.00 km ↑ 0 m");
        let (ft, unit) = Units::Imperial.height(METRES_PER_FOOT * 100.0);
        assert!((ft - 100.0).abs() < 1e-9 && unit == "ft");
        assert_eq!(Units::Metric.height(12.0), (12.0, "m"));
        // Never broken apart: no separator of the place line inside, and
        // the bundled font draws the arrow.
        let t = ridden_text(123_456.0, Some(12_345.0), Units::Imperial);
        assert!(!t.contains(" | ") && !t.contains(", "), "{t}");
        assert!(crate::font::covers(&t), "{t}");
        let place = format!("Test Hills | {t} | 0:00:24 | riders: 3");
        assert!(wrap_hud_lines(&place, 30).lines().any(|l| l.contains(&t)));
    }

    #[test]
    fn units_convert_speed_and_distance() {
        assert_eq!(Units::Metric.distance(12_340.0), (12.34, "km"));
        let (mi, unit) = Units::Imperial.distance(METRES_PER_MILE * 3.0);
        assert!((mi - 3.0).abs() < 1e-12 && unit == "mi");
        assert_eq!("imperial".parse(), Ok(Units::Imperial));
        assert!("furlongs".parse::<Units>().is_err());
    }

    /// A straight road along x: flat 200 m, +8 % for 500 m, -4 % to 1 km.
    fn ramp() -> Route {
        let pts = (0..=200)
            .map(|i| {
                let x = f64::from(i) * 5.0;
                let y = if x <= 200.0 {
                    0.0
                } else if x <= 700.0 {
                    (x - 200.0) * 0.08
                } else {
                    40.0 - (x - 700.0) * 0.04
                };
                [x, y, 0.0]
            })
            .collect();
        Route::from_points("ramp", "Ramp", pts, false, 6.0).unwrap()
    }

    #[test]
    fn profile_bars_are_coloured_by_gradient() {
        let r = ramp();
        let p = ElevationProfile::sample(&r, 150.0, &ProfileSpec::default());
        let bars = profile_bars(&p);
        assert_eq!(bars.len(), p.heights.len() - 1);
        // Slots from 0 m (rider at 150 m): flat behind, then the climb,
        // then the descent, then nothing after the finish (1 km).
        let first = bars[0].unwrap();
        assert_eq!((first.band, first.behind), (GradeBand::Flat, true));
        assert!((first.level - PROFILE_BASE).abs() < 0.02, "{first:?}");
        let climb = bars[20].unwrap(); // 300 … 315 m
        assert_eq!((climb.band, climb.behind), (GradeBand::Hard, false));
        assert_eq!(bars[60].unwrap().band, GradeBand::Descent); // 900 m
        assert!(bars[70].is_none() && bars.last().unwrap().is_none());
        // The top of the climb is the top of the chart.
        let top = bars.iter().flatten().map(|b| b.level).fold(0.0, f64::max);
        assert!(top > 0.95, "{top}");
        assert_eq!(
            profile_caption(&p, 1500.0, Units::Metric),
            "next 1.5 km  +40 m  -11 m"
        );
    }

    #[test]
    fn band_colours_differ_and_dim_behind() {
        use GradeBand::*;
        let all = [Descent, Flat, Moderate, Hard, VeryHard, Wall];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(band_color(*a, false), band_color(*b, false));
            }
            assert!(band_color(*a, true).alpha() < band_color(*a, false).alpha());
        }
    }

    fn panel_display(app: &mut App) -> Display {
        let w = app.world_mut();
        w.query_filtered::<&Node, With<ProfilePanel>>()
            .single(w)
            .unwrap()
            .display
    }

    #[test]
    fn profile_panel_follows_the_rider_and_the_toggle() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(RideView::new(ramp()))
            .init_resource::<ShowProfile>()
            .init_resource::<LookAhead>()
            .init_resource::<Units>()
            .add_systems(Startup, spawn_hud)
            .add_systems(Update, (update_look_ahead, update_profile).chain());
        app.update();
        // No rider yet: hidden.
        assert_eq!(panel_display(&mut app), Display::None);
        app.world_mut()
            .resource_mut::<RideView>()
            .riders
            .push(crate::RiderView {
                id: RiderId(1),
                name: "me".into(),
                state: ocw_sim::RiderState {
                    distance: 400.0,
                    ..default()
                },
                power_w: 0.0,
                cadence_rpm: None,
                heart_rate_bpm: None,
                is_local: true,
                bike: Default::default(),
                look: None,
                parts: Vec::new(),
                crash: None,
                wobble: 0.0,
                damage: None,
                cue: Default::default(),
                signs: Default::default(),
            });
        app.update();
        assert_eq!(panel_display(&mut app), Display::Flex);
        let w = app.world_mut();
        let caption = w
            .query_filtered::<&Text, With<ProfileCaption>>()
            .single(w)
            .unwrap()
            .0
            .clone();
        assert!(caption.starts_with("next 1.5 km  +23 m"), "{caption}");
        // Imperial: the drawn caption in miles and feet; metric again after.
        let drawn = |app: &mut App, units: Units| {
            app.insert_resource(units);
            app.update();
            let w = app.world_mut();
            w.query_filtered::<&Text, With<ProfileCaption>>()
                .single(w)
                .unwrap()
                .0
                .clone()
        };
        let imperial = drawn(&mut app, Units::Imperial);
        assert!(imperial.starts_with("next 0.9 mi  +77 ft  "), "{imperial}");
        assert!(imperial.ends_with(" ft"), "{imperial}");
        assert_eq!(drawn(&mut app, Units::Metric), caption);
        let w = app.world_mut();
        let coloured = w
            .query::<(&ProfileBar, &BackgroundColor)>()
            .iter(w)
            .filter(|(_, c)| c.0 != Color::NONE)
            .count();
        assert!(coloured > 30, "{coloured}");
        app.world_mut().resource_mut::<ShowProfile>().0 = false;
        app.update();
        assert_eq!(panel_display(&mut app), Display::None);
    }

    #[test]
    fn long_hud_lines_break_at_separators() {
        use super::wrap_hud_lines as w;
        assert_eq!(w("short | line", 40), "short | line");
        assert_eq!(w("aaaa | bbbb | cccc", 11), "aaaa | bbbb\ncccc");
        // Too long between separators: break at commas.
        assert_eq!(
            w("up: faster, down: slower, A: autodrive | F11: screen", 24),
            "up: faster, down: slower\nA: autodrive\nF11: screen"
        );
        // Line breaks of the input are kept; then words, a too long word
        // is cut (bug 2026-11-17: Bevy wrapped what was left by itself).
        assert_eq!(w("x\nabcdefghij", 4), "x\nabcd\nefgh\nij");
        assert_eq!(w("one two three", 9), "one two\nthree");
        // Nothing longer than the limit where a break is possible.
        let keys = "Vaduz-Malbun: Landstrasse | 12.34 km | 0:42:00 | riders: 4\nup: faster, down: slower, left/right: steer, A: autodrive, W: wild | mouse: camera, C: camera reset, R: restart, V: video | F11: screen | ` or F12: console";
        for max in [40, 80, 120] {
            assert!(
                w(keys, max).lines().all(|l| l.chars().count() <= max),
                "{max}"
            );
        }
        assert_eq!(w(keys, 1000), keys);
    }

    #[test]
    fn warming_junctions_keeps_the_selected_turn_in_the_current_frame() {
        let path = Arc::new(RidePath::start(
            Arc::new(ocw_world::plan::test_grid()),
            0,
            10.0,
            true,
            10.0,
            0,
        ));
        let (junction, at) = path.next_junction().unwrap();
        assert!(junction.exits.len() > 1);
        let mut rider = me();
        rider.state.distance = 10.0;
        let mut view = RideView::new(ocw_world::Route::test_loop());
        view.paths.insert(rider.id, path.clone());
        view.riders.push(rider);
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(view)
            .init_resource::<LookAhead>()
            .add_systems(Update, update_look_ahead);
        for turn in [
            junction.default,
            (junction.default + 1) % junction.exits.len(),
        ] {
            app.world_mut().resource_mut::<RideView>().junction = Some(crate::JunctionView {
                distance_m: at - 10.0,
                exits: Vec::new(),
                selected: turn,
                default: junction.default,
                locked: false,
                route: None,
            });
            app.update();
            let shown = app.world().resource::<LookAhead>().path.as_ref().unwrap();
            let direct = path.preview(10.0, LOOK_AHEAD_M, Some(turn)).unwrap();
            assert_eq!(shown.end_m(), direct.end_m());
            assert_eq!(shown.sample(at + 50.0), direct.sample(at + 50.0));
        }
        app.world_mut().resource_mut::<RideView>().paths.clear();
        app.update();
        assert!(app.world().resource::<LookAhead>().path.is_none());
    }

    fn me() -> crate::RiderView {
        crate::RiderView {
            id: RiderId(1),
            name: "Ada Rider".into(),
            state: ocw_sim::RiderState {
                distance: 400.0,
                ..default()
            },
            power_w: 200.0,
            cadence_rpm: Some(80.0),
            heart_rate_bpm: None,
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

    /// The profile keeps its size on desktops and narrows and flattens on
    /// a phone, off the road's middle.
    #[test]
    fn the_compact_profile_is_smaller() {
        use crate::hud_fit::{
            HudLayout,
            tests::{PHONE_LANDSCAPE, PHONE_PORTRAIT},
        };
        assert_eq!(
            profile_size(Vec2::new(1280.0, 720.0), false),
            Vec2::new(300.0, 56.0)
        );
        for ui in [PHONE_PORTRAIT, PHONE_LANDSCAPE] {
            let l = HudLayout::of(ui, 1.0);
            let s = profile_size(l.ui_px, l.compact);
            assert!(
                s.x <= l.ui_px.x * 0.4 && s.x <= l.ui_px.y * 0.5 && s.x >= PROFILE_MIN_W,
                "{ui}: {s}"
            );
            assert_eq!(s.y, PROFILE_H_COMPACT);
            // Its right edge (12 px margin, 8 px padding each side) left of
            // 35 % of the width in landscape.
            assert!(
                12.0 + s.x + 16.0 < l.ui_px.x * 0.35 || l.narrow,
                "{ui}: {s}"
            );
        }
    }

    /// The status line (spec 3.2 *The status line*, H1) keeps clear of
    /// the other HUD boxes at desktop sizes and on phones in portrait (430
    /// × 932 and 360 × 740 CSS px): the bike computer's panel with the
    /// longest line – with every key (F1; the damage
    /// details are on the navi's Status screen since H2) – never reaches
    /// the elevation profile, the junction picker or the navi (on a phone
    /// the smaller one above the picker, which has room there), nor the
    /// top-right column; on the desktop the line is one row at 1920 px
    /// (two in narrower windows) and the map keeps its place; on a phone each row is one line and
    /// the panel stays in the top part.
    #[test]
    fn the_status_line_keeps_clear_of_the_other_hud_boxes() {
        use crate::hud_fit::HudLayout;
        use crate::navi_map::{fit_map, fit_map_compact};
        use crate::status_line::{row_width, rows, tests::longest, wrapped};
        use tests_support::{COLUMN_PX, status_panel_height};
        let keys = format!("{ROUTE_KEYS} | {DESKTOP_KEYS} | F1: keys");
        for (window, phone) in [
            (Vec2::new(1280.0, 720.0), false),
            (Vec2::new(1600.0, 900.0), false),
            (Vec2::new(1920.0, 1080.0), false),
            (Vec2::new(430.0, 932.0), true),
            (Vec2::new(360.0, 740.0), true),
        ] {
            let l = HudLayout::of(window, 1.0);
            assert_eq!(l.compact, phone, "{window}");
            let ui = l.ui_px;
            let room = if l.narrow {
                ui.x - 2.0 * TOP_MARGIN_PX
            } else {
                top_panel_max_px(ui.x, COLUMN_PX, 1.0)
            }
            .min(ui.x * 0.94)
            .floor();
            let line = longest(phone);
            let panel = if l.narrow {
                room
            } else {
                top_panel_width(ui.x, room, tests_support::longest_row())
            };
            let inner = panel - 2.0 * PANEL_PAD;
            let r = rows(&line, phone, inner);
            if phone {
                for row in &r {
                    assert_eq!(wrapped(&line, row, inner), 1, "{window}: {row:?}");
                }
            } else {
                let lines = wrapped(&line, &r[0], inner);
                let most = if ui.x >= 1900.0 { 1 } else { 2 };
                assert!(lines <= most, "{window}: {lines} lines");
            }
            let ps = profile_size(ui, l.compact);
            let profile = Rect::new(
                TOP_MARGIN_PX,
                ui.y - TOP_MARGIN_PX - (ps.y + 2.0 * 5.0 + 3.0 + 2.0 * 12.0 * 1.2 + 6.0),
                TOP_MARGIN_PX + ps.x + 16.0,
                ui.y - TOP_MARGIN_PX,
            );
            let fan = crate::junction::fan_box(ui, Some(profile));
            let column = if l.narrow {
                None
            } else {
                Some(Rect::new(
                    ui.x - COLUMN_PX - TOP_MARGIN_PX,
                    TOP_MARGIN_PX,
                    ui.x - TOP_MARGIN_PX,
                    70.0,
                ))
            };
            // The panel as wide as its widest row (the plain line) or the
            // whole width (the keys, the damage details), centred.
            let line_w = r
                .iter()
                .map(|row| row_width(&line, row))
                .fold(0.0f32, f32::max);
            let top_of = |small: &str| {
                let pw = if small.is_empty() {
                    (line_w + 2.0 * PANEL_PAD).min(panel)
                } else {
                    panel
                };
                let left = top_panel_left(ui.x, pw, room);
                Rect::new(
                    left,
                    TOP_MARGIN_PX,
                    left + pw,
                    TOP_MARGIN_PX + status_panel_height(panel, phone, small),
                )
            };
            let plain = top_of("");
            let avoid = |top: Rect| -> Vec<Rect> { std::iter::once(top).chain(column).collect() };
            // A phone has the smaller navi above the junction picker
            // (spec 3.2 H2).
            let fit = |top: Rect| {
                if phone {
                    fit_map_compact(ui, fan, Some(profile), &avoid(top))
                } else {
                    fit_map(ui, fan, Some(profile), &avoid(top))
                }
            };
            let map_plain = fit(plain);
            assert!(map_plain.is_some(), "{window}: the navi has room");
            for (name, top) in [("plain", plain), ("keys", top_of(&keys))] {
                let what = format!("{window} {name}");
                assert!(
                    top.intersect(profile).is_empty(),
                    "{what}: {top:?} profile {profile:?}"
                );
                assert!(
                    top.intersect(fan).is_empty(),
                    "{what}: {top:?} picker {fan:?}"
                );
                if let Some(c) = column {
                    assert!(top.intersect(c).is_empty(), "{what}: {top:?} column {c:?}");
                }
                let map = fit(top);
                if let Some(m) = map {
                    assert!(
                        top.intersect(m.rect).is_empty(),
                        "{what}: {top:?} map {m:?}"
                    );
                    assert!(m.rect.intersect(profile).is_empty(), "{what}");
                    assert!(m.rect.intersect(fan).is_empty(), "{what}: picker");
                }
                if !phone {
                    // Its place and size; only the room above it differs.
                    assert_eq!(
                        map.map(|m| (m.rect, m.map)),
                        map_plain.map(|m| (m.rect, m.map)),
                        "{what}: the map keeps its place"
                    );
                }
            }
            // The status line stands centred: on the desktop always, on
            // a phone as far as the margins let it.
            // Centred, or (a line wider than the centred room) shifted
            // left just enough: against the room's right end.
            let mid = (plain.min.x + plain.max.x) / 2.0;
            assert!(
                (mid - ui.x / 2.0).abs() <= 2.0
                    || (plain.max.x - TOP_MARGIN_PX - room).abs() <= 0.5,
                "{window}: centre {mid}, {plain:?}"
            );
            // The plain line is low: two rows of numbers on a phone, one
            // or two on the desktop.
            let room = if phone { 0.2 } else { 0.15 };
            assert!(plain.max.y < ui.y * room, "{window}: {plain:?}");
            if phone {
                assert!(top_of(&keys).max.y < ui.y * 0.5, "{window}");
            }
        }
    }

    /// A ride starts with one short line (faster, stop, steer, F1) for
    /// [`KeyHelp::FIRST_S`] seconds; F1 (or "?") shows every key until it
    /// is pressed again; a new ride (or a restart) starts with the short
    /// line again. Through the HUD: the small lines have the short line,
    /// then nothing, then every key.
    #[test]
    fn a_ride_starts_with_one_short_key_line_and_f1_shows_them_all() {
        use HelpLine::{Full, None as Nothing, Short};
        let mut h = KeyHelp::default();
        assert_eq!(h.update(0.0, false, 0.0), Nothing, "not riding");
        assert_eq!(h.update(1.0, true, 0.0), Short);
        assert_eq!(h.update(8.9, true, 7.9), Short);
        assert_eq!(h.update(9.1, true, 8.1), Nothing, "after 8 s");
        h.toggle();
        assert_eq!(h.update(40.0, true, 39.0), Full, "F1");
        assert_eq!(h.update(400.0, true, 399.0), Full, "until F1 again");
        h.toggle();
        assert_eq!(h.update(401.0, true, 400.0), Nothing);
        // F1 on the short line shows every key at once, F1 again nothing.
        let mut e = KeyHelp::default();
        assert_eq!(e.update(0.0, true, 0.0), Short);
        e.toggle();
        assert_eq!(e.update(1.0, true, 1.0), Full);
        e.toggle();
        assert_eq!(e.update(2.0, true, 2.0), Nothing);
        // A restart (the ride's time goes back) starts again.
        assert_eq!(h.update(402.0, true, 0.5), Short, "restart");
        assert_eq!(h.update(411.0, true, 9.0), Nothing);
        // Under the start cover the seconds do not run (a slow start took
        // longer than the line shows); once gone it does not come back.
        let mut c = KeyHelp {
            held: true,
            ..KeyHelp::default()
        };
        c.update(0.0, true, 0.0);
        c.update(60.0, true, 60.0);
        for t in 0..60 {
            c.update(f64::from(t), true, f64::from(t));
        }
        c.held = false;
        assert_eq!(c.update(60.0, true, 60.0), Short, "the ride is in sight");
        assert_eq!(c.update(68.0, true, 68.0), Nothing);
        c.held = true;
        assert_eq!(c.update(69.0, true, 69.0), Nothing, "the workshop");
        // Through the HUD, with F1 pressed.
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<ButtonInput<KeyCode>>()
            .add_message::<bevy::input::keyboard::KeyboardInput>()
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(200),
            ))
            .insert_resource(RideView::new(ramp()))
            .init_resource::<Units>()
            .init_resource::<AppKeys>()
            .init_resource::<TopPanelWidth>()
            .init_resource::<KeyHelp>()
            .add_systems(Startup, spawn_hud)
            .add_systems(Update, (key_help_keys, update_hud).chain());
        app.world_mut().resource_mut::<RideView>().riders.push(me());
        let small = |app: &mut App| {
            let w = app.world_mut();
            w.query_filtered::<&Text, With<HudSmallText>>()
                .single(w)
                .unwrap()
                .0
                .clone()
        };
        app.update();
        app.update();
        assert_eq!(small(&mut app), SHORT_KEYS, "one short line");
        // 200 ms a frame (under the virtual clock's 250 ms cap): 9 s.
        for _ in 0..45 {
            app.update();
        }
        assert_eq!(small(&mut app), "", "gone after a few seconds");
        let press = |app: &mut App| {
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(KeyCode::F1);
            app.update();
            let mut k = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            k.release(KeyCode::F1);
            k.clear();
            app.update();
        };
        press(&mut app);
        let all = small(&mut app).replace('\n', " ");
        for key in ["up: faster", "A: autodrive", "P: photo", "F1: keys"] {
            assert!(all.contains(key), "F1 shows {key}: {all}");
        }
        assert!(!all.contains("all keys"), "not the short line: {all}");
        press(&mut app);
        assert_eq!(small(&mut app), "", "F1 hides them");
    }

    /// The flight's keys end before the inspection panel, so how to land
    /// can be read with the panel on (it covered their right end).
    #[test]
    fn the_flights_keys_wrap_before_the_inspection_panel() {
        let keys = "Up/Down: faster/slower, Left/Right: bank, G: land, ".repeat(6);
        for ui_w in [1280.0, 1920.0, 3840.0] {
            let k = flight_keys_width(ui_w);
            let (_, text) = top_panel_text(k, "", &keys);
            let widest = text.lines().map(|l| l.chars().count()).max().unwrap() as f32;
            let right = TOP_MARGIN_PX + 2.0 * PANEL_PAD + widest * SMALL_CHAR_W;
            // The panel at its widest: 45 % and its padding, 12 px from the edge.
            assert!(right < ui_w * 0.55 - 28.0, "{ui_w}: {right}");
            assert!(widest * SMALL_CHAR_W > ui_w * 0.3, "{ui_w}: uses the room");
        }
        // Through the HUD: narrower lines only while the width is set.
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(RideView::new(ramp()))
            .init_resource::<Units>()
            .init_resource::<AppKeys>()
            .insert_resource(TopPanelWidth(1700.0))
            .init_resource::<FlightKeysWidth>()
            .add_systems(Startup, spawn_hud)
            .add_systems(Update, update_hud);
        app.world_mut().resource_mut::<RideView>().flight = Some(crate::FlightView {
            keys: keys.clone(),
            ..Default::default()
        });
        let lines = |app: &mut App| {
            app.update();
            let w = app.world_mut();
            let mut q = w.query_filtered::<&Text, With<HudSmallText>>();
            q.single(w).unwrap().0.lines().count()
        };
        let wide = lines(&mut app);
        app.insert_resource(FlightKeysWidth(Some(flight_keys_width(1920.0))));
        assert!(lines(&mut app) > wide);
    }

    /// The road blocks are a HUD detail (debug, `hud.details`); the
    /// trainer's line left the top for the navi's Status screen (spec 3.2
    /// H2: its *Device* field); the weather's credit stays.
    #[test]
    fn the_road_blocks_show_only_with_the_hud_details() {
        let mut v = RideView::new(ramp());
        v.riders.push(me());
        v.status =
            "Virtual trainer 200 W | trainer SIM +1.2 % (difficulty 50 %) | autodrive".into();
        v.status_compact = Some("autodrive".into());
        v.road_blocks = Some("road blocks 3 of 9".into());
        assert_eq!(small_lines(&v, None, false, false), "");
        let d = small_lines(&v, None, true, false);
        assert_eq!(d, "road blocks 3 of 9", "no trainer line at the top");
        assert_eq!(small_lines(&v, None, true, true), "road blocks 3 of 9");
        let mut w = crate::weather::tests::view_of("rain");
        w.attribution = Some("Weather: MET Norway, CC BY 4.0".into());
        v.weather = Some(w);
        assert_eq!(
            small_lines(&v, Some("keys".into()), false, false),
            "keys\nWeather: MET Norway, CC BY 4.0"
        );
    }

    #[test]
    fn hud_width_in_characters() {
        // The panel's width: its padding off, one character to spare.
        assert_eq!(panel_chars(920.0, SMALL_FONT), 99);
        assert_eq!(panel_chars(100.0, BIG_FONT), 10);
        // 800x600: about 80 characters of the small font.
        assert!((75..=85).contains(&super::small_chars_for(800.0)));
        assert!(super::small_chars_for(2560.0) > 250);
        assert_eq!(super::small_chars_for(10.0), 10);
    }

    /// Regression (spec 3.40): the GPS line shows while the view has a
    /// position and the line is on, bottom left under the elevation
    /// profile, and hides without a position.
    #[test]
    fn the_gps_line_follows_the_view() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(RideView::new(Route::test_loop()))
            .init_resource::<ShowProfile>()
            .init_resource::<ShowGps>()
            .init_resource::<HudGpsLine>()
            .init_resource::<Units>()
            .add_systems(Startup, spawn_hud)
            .add_systems(Update, update_gps);
        app.update();
        let state = |app: &mut App| {
            let w = app.world_mut();
            let display = w
                .query_filtered::<&Node, With<HudGps>>()
                .single(w)
                .unwrap()
                .display;
            let text = w
                .query_filtered::<&Text, With<HudGpsText>>()
                .single(w)
                .unwrap()
                .0
                .clone();
            (display, text, w.resource::<HudGpsLine>().0.clone())
        };
        assert_eq!(state(&mut app).0, Display::None, "no position: hidden");
        app.world_mut().resource_mut::<RideView>().position = Some((47.139961, 9.521512, 455.2));
        app.update();
        // (No HUD details needed: they are off.)
        let line = "47.13996° N  9.52151° E  455 m".to_string();
        assert_eq!(
            state(&mut app),
            (Display::Flex, line.clone(), Some(line.clone()))
        );
        // The altitude follows the units setting.
        app.insert_resource(Units::Imperial);
        app.update();
        assert_eq!(state(&mut app).1, "47.13996° N  9.52151° E  1493 ft");
        app.insert_resource(Units::Metric);
        app.update();
        assert_eq!(state(&mut app).1, line);
        // hud.gps off hides it, on shows it again.
        app.world_mut().resource_mut::<ShowGps>().0 = false;
        app.update();
        assert_eq!(state(&mut app).0, Display::None);
        assert_eq!(state(&mut app).2, None);
        app.world_mut().resource_mut::<ShowGps>().0 = true;
        app.update();
        assert_eq!(state(&mut app).0, Display::Flex);
        // Its place: in the bottom-left column, after the profile.
        let w = app.world_mut();
        let gps = w
            .query_filtered::<Entity, With<HudGps>>()
            .single(w)
            .unwrap();
        let parent = w.get::<ChildOf>(gps).unwrap().parent();
        let node = w.get::<Node>(parent).unwrap();
        assert!(node.bottom != Val::Auto && node.left != Val::Auto);
        let kids: Vec<Entity> = w.get::<Children>(parent).unwrap().iter().collect();
        assert_eq!(kids.last(), Some(&gps), "under the elevation profile");
        assert!(kids.iter().any(|k| w.get::<ProfilePanel>(*k).is_some()));
    }

    #[test]
    fn gps_line_hemispheres_and_rounding() {
        assert_eq!(
            super::gps_line(47.123454, 9.532104, 812.4, Units::Metric),
            "47.12345° N  9.53210° E  812 m"
        );
        assert_eq!(
            super::gps_line(-33.856785, -151.215296, -3.6, Units::Metric),
            "33.85679° S  151.21530° W  -4 m"
        );
        // Rounds to zero: no southern / western hemisphere.
        assert_eq!(
            super::gps_line(-0.000001, -0.000004, 0.0, Units::Metric),
            "0.00000° N  0.00000° E  0 m"
        );
    }

    #[test]
    fn version_label_in_the_lower_right_corner() {
        use super::*;
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(VersionLabel("0.1.0-abc1234".into()));
        add_version_label(&mut app);
        app.update();
        let mut q = app
            .world_mut()
            .query_filtered::<(&Text, &Node), With<VersionText>>();
        let (text, node) = q.single(app.world()).unwrap();
        assert_eq!(text.0, "0.1.0-abc1234");
        assert_eq!(node.position_type, PositionType::Absolute);
        assert!(node.bottom != Val::Auto && node.right != Val::Auto);
        assert!(node.top == Val::Auto && node.left == Val::Auto);
        // A later change reaches the text.
        app.world_mut().resource_mut::<VersionLabel>().0 = "0.2.0".into();
        app.update();
        let mut q = app.world_mut().query_filtered::<&Text, With<VersionText>>();
        assert_eq!(q.single(app.world()).unwrap().0, "0.2.0");
    }
}
