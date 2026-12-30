//! In-game menu overlay (spec §3.2.1) and the input context.
//!
//! The menu's model (pages, focus, page stack) lives in the app; this module
//! only draws the [`MenuView`] resource, as the HUD draws `RideView`, and
//! reports mouse hover / clicks as [`MenuPointer`] events. Ten-foot theme:
//! text sizes are a share of the window height, high contrast, a clearly
//! visible focus frame. Value rows ("Label:  < value >") have tappable
//! ‹ › arrows (mouse and touch reach every value, spec §3.2.2); a page
//! with a [`MenuGrid`] (the weather presets, spec §14 Phase 9, S5) is
//! drawn as a grid of icon cells instead of a list.
//!
//! [`InputContext`] says who gets the keyboard, mouse and gamepad this
//! frame: the ride, the menu or the console. Ride input systems run only in
//! [`InputContext::Ride`] (see [`ride_input`]).

use bevy::picking::events::{PointerClick, PointerOver, PointerPress};
use bevy::picking::pointer::{PointerButton, PointerPressState};
use bevy::prelude::*;
use bevy::text::FontSize;

use crate::console::ConsoleState;

/// Who receives the input this frame (spec §3.2.1).
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum InputContext {
    /// Ride inputs (power, steering, camera, R, V, …) are active.
    #[default]
    Ride,
    /// The menu is open: arrows, Enter, the gamepad's buttons belong to it.
    Menu,
    /// The console is open (over the ride or over the menu): it gets the keys.
    Console,
    /// The workshop scene is open (spec §14 Phase 4, 4A): its own input.
    Workshop,
    /// The desktop shares its trainer with a browser and shows the
    /// *Sharing* screen instead of its ride (spec 14 Phase 10, 10D.2):
    /// no ride input; Enter / the pad's Confirm stops sharing, Esc opens
    /// the menu.
    Sharing,
}

impl InputContext {
    /// The context for these overlay states: the console wins over the menu.
    pub fn of(console_open: bool, menu_open: bool) -> Self {
        Self::with_workshop(console_open, menu_open, false)
    }

    /// [`InputContext::of`] with the workshop scene: the console wins,
    /// then the menu, then the workshop.
    pub fn with_workshop(console_open: bool, menu_open: bool, workshop_open: bool) -> Self {
        Self::with_screens(console_open, menu_open, false, workshop_open)
    }

    /// [`InputContext::with_workshop`] with the *Sharing* screen: the
    /// console, then the menu, then the Sharing screen (it replaces the
    /// ride, also a workshop opened before), then the workshop.
    pub fn with_screens(
        console_open: bool,
        menu_open: bool,
        sharing: bool,
        workshop_open: bool,
    ) -> Self {
        if console_open {
            Self::Console
        } else if menu_open {
            Self::Menu
        } else if sharing {
            Self::Sharing
        } else if workshop_open {
            Self::Workshop
        } else {
            Self::Ride
        }
    }
}

/// Run condition for ride input systems: only in [`InputContext::Ride`]
/// (also when there is no context at all, e.g. in a test without the menu).
pub fn ride_input(context: Option<Res<InputContext>>) -> bool {
    context.is_none_or(|c| *c == InputContext::Ride)
}

/// What the menu shows; written by the app's menu model.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct MenuView {
    pub open: bool,
    pub title: String,
    /// Status strip under the title (top page: power, speed, trainer).
    pub status: String,
    /// Description paragraphs (placeholder pages, confirmation questions).
    pub text: Vec<String>,
    /// Lines drawn large between the status and the text, never dropped
    /// for room: the trust dialog's fingerprint (spec §4.7 *User keys*).
    pub emphasis: Vec<String>,
    /// Draw the panel wide (as a grid page): a page with long text that
    /// must all fit (the trust dialog).
    pub wide: bool,
    pub items: Vec<String>,
    pub focused: usize,
    /// Control hint at the bottom.
    pub hint: String,
    /// Items drawn dimmed (they do nothing: not available, not yours);
    /// missing entries are not dimmed.
    pub dimmed: Vec<bool>,
    /// Draw the items as a grid of these cells (one per item).
    pub grid: Option<MenuGrid>,
    /// Markers drawn with the items (the rider list: who flies in unicorn
    /// mode, the damage dot); missing entries have none.
    pub marks: Vec<RowMark>,
    /// A bar chart between the text and the items (the training history's
    /// power curve, spec §14 Phase 7).
    pub chart: Option<MenuChart>,
    /// A small map beside the chart (a ride's track in the training
    /// history, spec 14 Phase 7, 7A), at the chart's height; alone where
    /// there is no chart.
    pub map: Option<MenuMap>,
    /// Draw the items as a month calendar (spec §14 Phase 9 S9a): items
    /// 0–41 the days, then the buttons ([`MenuCalendar`]).
    pub calendar: Option<MenuCalendar>,
    /// Dock the panel at the window's left edge, narrower and without the
    /// dark veil, so the scene beside it stays visible (the character
    /// editor: the rider framed in the free space, spec §14 Phase 4, 4N
    /// *Visual editor*).
    pub side: bool,
    /// The echo test page's meters and waveforms between the text and the
    /// items (spec 7.1.14), drawn from [`crate::echo_scope::EchoScope`].
    pub scope: bool,
    /// Dock the panel at the window's right edge at its normal width,
    /// without the veil: World → Regions, the globe on the window's left
    /// beside it (spec 4.7.4 R-2 / R-3).
    pub dock_right: bool,
    /// A strip at the window's lower edge without the veil, so the room
    /// behind it stays visible: a ride being loaded (spec 3.2.8).
    pub strip: Option<MenuStrip>,
    /// The start room's list (spec 3.2.8), one per item: a narrow panel at
    /// the window's left edge without the veil, each row with its picture
    /// and a small second line.
    pub list: Option<Vec<ListRow>>,
    /// What stands beside the start room's narrow panel (spec 3.2.8 *Built
    /// alike*): right of a list the card of its focused row, left of a card
    /// the list it is from. Only where the window is wide enough
    /// ([`COMPANION_MIN_ASPECT`]); it says nothing the pages do not.
    pub companion: Option<MenuCompanion>,
    /// Things in the room that are the same as a row: a click or tap on one
    /// counts on its row.
    pub things: Vec<MenuThing>,
    /// Places in the room beside the page that are no row of it: the days of
    /// the wall calendar and its arrows ([`MenuPointerEvent::Spot`]).
    pub spots: Vec<MenuSpot>,
    /// Drawn over a ride's cover (the page of the ride that waits for its
    /// trainer, spec 3.2.8).
    pub over_cover: bool,
}

/// The panel beside the page's ([`MenuView::companion`]): it has no focus.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MenuCompanion {
    /// Left of the page's panel, else right of it.
    pub left: bool,
    pub title: String,
    pub status: String,
    pub text: Vec<String>,
    pub rows: Vec<CompanionRow>,
    /// The row of the page a click on it counts on (a card's); without, each
    /// of its rows says which it is ([`MenuPointerEvent::Beside`]).
    pub click: Option<usize>,
}

/// A row of a [`MenuCompanion`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompanionRow {
    pub label: String,
    pub row: ListRow,
    /// The one the card is of.
    pub current: bool,
}

/// A thing in the room with a row's meaning ([`MenuView::things`]): its box
/// in the window (shares of its width and height: left, top, right, bottom)
/// and the item.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MenuThing {
    pub rect: [f32; 4],
    pub item: usize,
}

/// The narrowest window (width / height) with room for a companion and the
/// thing in the room beside two panels.
pub const COMPANION_MIN_ASPECT: f32 = 1.55;

/// A row of the start room's list ([`MenuView::list`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ListRow {
    /// `None`: Previous, Next.
    pub icon: Option<RowIcon>,
    /// The small line under the label, or two of them (each at most
    /// [`LIST_SECOND_CHARS`] long).
    pub second: String,
    /// Marked: what the rider needs first (*Connect your trainer*), or what
    /// the card is for (*Join*).
    pub mark: bool,
    /// Grey, though it opens: a full room.
    pub grey: bool,
}

pub use crate::room_icons::RowIcon;

/// The loading strip ([`MenuView::strip`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MenuStrip {
    /// The bar's filled part (0 – 1); `None`: how far is not known, no bar.
    pub fraction: Option<f32>,
}

/// A month view (World → Time → Calendar): the buttons over the grid (items
/// [`CALENDAR_DAYS`] … `+ 6`), the weekdays, six weeks of days (items 0 –
/// 41), the time stepper, Select and Back under it, the legend of the bands.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct MenuCalendar {
    /// "November 2026".
    pub title: String,
    /// "Mon" … "Sun", in the grid's order.
    pub weekdays: Vec<String>,
    pub days: Vec<CalendarDay>,
    /// The labels of the items after the days: seven buttons over the grid,
    /// then the time stepper, Select ("Select Tue 17 Nov 2026") and Back.
    pub controls: Vec<String>,
    /// The bands' colours and names (sRGB 0–1), then the moon's glyphs.
    pub legend: Vec<(String, [f32; 3])>,
    pub moon_legend: String,
}

/// Days of a [`MenuCalendar`] (six weeks).
pub const CALENDAR_DAYS: usize = 42;
/// Buttons over the grid.
pub const CALENDAR_BUTTONS: usize = 7;
/// Select's place among the items under the grid (the time stepper, Select,
/// Back).
pub const CALENDAR_SELECT: usize = 1;

/// One day of a [`MenuCalendar`].
#[derive(Debug, Default, Clone, PartialEq)]
pub struct CalendarDay {
    /// "16".
    pub label: String,
    /// The look of the day at the rider's place and altitude (sRGB 0–1).
    pub band: Option<[f32; 3]>,
    /// The moon's main phase that day ("●", "○", "◑", "◐").
    pub moon: Option<String>,
    /// A day of the neighbouring months (drawn faint).
    pub outside: bool,
    /// Today (the real date at the place).
    pub today: bool,
    /// The world clock's date (a frame, as a grid's current choice).
    pub selected: bool,
}

/// A bar chart of a menu page: one bar per value, an optional mark per bar
/// (the personal best), drawn between the description and the items.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct MenuChart {
    /// The line over the bars ("Power curve: bars this ride, lines your best").
    pub caption: String,
    pub bars: Vec<ChartBar>,
}

/// A ride's track drawn as a small north-up map ([`ocw_map::ride`]).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct MenuMap {
    /// The line over the picture ("Track (north up)").
    pub caption: String,
    /// Latitude, longitude (degrees).
    pub track: Vec<[f64; 2]>,
    /// The scale bar in miles / feet.
    pub imperial: bool,
    /// For each point of `track`: on an off-road part, drawn in its own
    /// colour (the GPX preview of *Host a ride*, spec 2.7); empty: all on
    /// the roads.
    pub offroad: Vec<bool>,
    /// The parts of a GPX not ridden – not built yet (spec 4.7.5 W3 (a)):
    /// polylines of latitude / longitude drawn dashed under the route.
    pub outside: Vec<Vec<[f64; 2]>>,
}

/// The map picture's pixels (square) and its side (vh; the chart's
/// height without its caption).
const MAP_PX: u32 = 320;
/// The scale bar's label (vh).
const MAP_SCALE_VH: f32 = 1.8;

/// One bar of a [`MenuChart`].
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ChartBar {
    /// Under the bar ("5s", "20m").
    pub label: String,
    /// Its height, 0–1 of the chart.
    pub value: f32,
    /// Over the bar ("812").
    pub text: String,
    /// A line across the bar at this height (0–1): the best so far.
    pub mark: Option<f32>,
    /// Drawn highlighted (the bar is the best so far).
    pub best: bool,
}

/// Markers of one list item (spec §14 Phase 13E, 12F: the rider list).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct RowMark {
    /// A small unicorn before the label: the rider flies in unicorn mode.
    pub unicorn: bool,
    /// A speaker before the label: the own Echo rider (spec 7 *Echo bot*;
    /// [`crate::echo_tag::EchoIcon`]).
    pub echo: bool,
    /// A dot after the label: its icon (the status shapes of the UI font,
    /// never colour alone) and colour (sRGB 0–1).
    pub dot: Option<(String, [f32; 3])>,
    /// A text field typed into in place: the cursor letter's place in the
    /// label (characters), drawn highlighted (spec 3.2.1 *Text fields*).
    pub cursor: Option<usize>,
}

/// A page drawn as a grid (spec §14 Phase 9, S5: the weather presets).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct MenuGrid {
    pub columns: usize,
    /// One per item, in the items' order.
    pub cells: Vec<GridCell>,
}

/// One cell of a [`MenuGrid`]: an icon over a label.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct GridCell {
    pub label: String,
    pub icon: Option<ocw_weather::icon::Icon>,
    /// A colour swatch instead of an icon (sRGB; skin, hair, facial hair).
    pub swatch: Option<[u8; 3]>,
    /// A rendering of the model instead of an icon (the character
    /// editor's tiles, spec §14 Phase 4, 4N: [`crate::thumbs`]).
    pub thumb: Option<crate::thumbs::ThumbKey>,
    /// The current choice (a thin frame).
    pub marked: bool,
}

impl MenuView {
    fn is_dimmed(&self, i: usize) -> bool {
        self.dimmed.get(i).copied().unwrap_or(false)
    }

    fn mark(&self, i: usize) -> Option<&RowMark> {
        self.marks.get(i)
    }
}

/// A place in the room to press ([`MenuView::spots`]): its box as a
/// [`MenuThing`]'s, and whether a ring is drawn round it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MenuSpot {
    pub rect: [f32; 4],
    pub ring: bool,
}

/// The unicorn marker's size (vh; the impostor picture's 4 : 3).
const UNICORN_MARK_VH: (f32, f32) = (4.4, 3.3);

/// Mouse events on the menu since the app last read them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuPointerEvent {
    /// The pointer moved onto item `i`.
    Hover(usize),
    /// Item `i` was clicked (primary button).
    Click(usize),
    /// Right click anywhere on the menu: back.
    Back,
    /// The ‹ (−1) or › (+1) arrow of value row `i` was clicked or tapped.
    Step(usize, i8),
    /// A horizontal swipe over the menu (touch): +1 to the left (the next
    /// month of the calendar), −1 to the right.
    Swipe(i8),
    /// The VR laser pointer's dot moved onto item `i` (spec 14I *Sticks
    /// everywhere*, stage 2): the focus follows, as a moving mouse's hover.
    Aim(usize),
    /// Row `i` of the list beside a card ([`MenuView::companion`]) was
    /// clicked.
    Beside(usize),
    /// A place in the room ([`MenuView::spots`]) was clicked.
    Spot(usize),
}

/// A finished touch moved by (`dx`, `dy`) px in a window `width` px wide:
/// a swipe if it went mostly sideways over 8 % of the width.
pub fn swipe_dir(dx: f32, dy: f32, width: f32) -> Option<i8> {
    (dx.abs() > 0.08 * width && dx.abs() > 2.0 * dy.abs()).then_some(if dx < 0.0 { 1 } else { -1 })
}

/// Swipes over the open menu (the calendar's months, spec §14 Phase 9 S9a).
fn detect_swipe(
    touches: Option<Res<Touches>>,
    view: Res<MenuView>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    mut pointer: ResMut<MenuPointer>,
) {
    let Some(touches) = touches else { return };
    if !view.open {
        return;
    }
    let width = windows.single().map_or(1280.0, |w| w.width());
    for t in touches.iter_just_released() {
        let d = t.position() - t.start_position();
        if let Some(dir) = swipe_dir(d.x, d.y, width) {
            pointer.0.push(MenuPointerEvent::Swipe(dir));
        }
    }
}

/// A button or finger went down on a row and is not up again. The rows
/// are not drawn anew meanwhile: a click counts only when press and release
/// meet the same entity, so a label that changed in between (the picked
/// road's name, a download's percent) would swallow it.
#[derive(Resource, Debug, Default)]
struct RowPressed(bool);

/// Where the row drawn as `label` at `i` is in the menu's `items` now
/// (`None`: gone). Rows may have come or gone while it was pressed.
fn row_now(label: &str, i: usize, items: &[String]) -> Option<usize> {
    fn name(l: &str) -> &str {
        l.split_once(":  ").map_or(l, |(n, _)| n)
    }
    let is = |l: &String| name(l) == name(label);
    if items.get(i).is_some_and(is) {
        return Some(i);
    }
    items.iter().position(is)
}

#[derive(Resource, Debug, Default)]
pub struct MenuPointer(pub Vec<MenuPointerEvent>);

/// Where the open menu's tap targets are (window px, logical – CSS px in
/// the browser: `[left, top, width, height]`): each item's row or cell by
/// its index, and the ‹ / › arrows of the value rows (item, −1 / +1,
/// box). For the touch tests (`window.ocw.menu()`: a tap needs a place)
/// and the checks of the targets' sizes.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct MenuBoxes {
    pub rows: Vec<Option<[f32; 4]>>,
    pub arrows: Vec<(usize, i8, [f32; 4])>,
    /// Beside the panel: the things of the room, then the companion's rows
    /// or the companion as a whole, with what a tap there means.
    pub beside: Vec<(MenuPointerEvent, [f32; 4])>,
    /// The panels themselves: what lies under one takes no tap through its
    /// gaps.
    pub panels: Vec<[f32; 4]>,
    /// The echo test page's meters (spec 7.1.14), while shown.
    pub scope: Option<[f32; 4]>,
}

/// A value row's ‹ or › arrow (the item, −1 / +1).
#[derive(Component)]
struct MenuArrow(usize, i8);

/// The open menu's targets in the pixels of the picture it is drawn into
/// (physical px of its UI camera's target: the VR menu panel's picture in
/// a headset session – spec 14I, the laser pointer – the window
/// otherwise): `[left, top, width, height]` per item, the value rows'
/// arrows. [`MenuBoxes`] has them in the window's logical px.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct MenuPanelBoxes {
    pub rows: Vec<Option<[f32; 4]>>,
    pub arrows: Vec<(usize, i8, [f32; 4])>,
}

/// A node's box in its target's physical px.
pub fn target_rect(c: &ComputedNode, t: &UiGlobalTransform) -> [f32; 4] {
    let scale = Vec2::new(t.matrix2.x_axis.length(), t.matrix2.y_axis.length());
    let size = c.size() * scale;
    let min = t.translation - size * 0.5;
    [min.x, min.y, size.x, size.y]
}

/// A tap whose start and end fall in one frame (a slow phone, a stall):
/// the picking never sees a finger over a row, so the row under it is
/// found in [`MenuBoxes`] (an arrow first) – unless the picking clicked.
fn quick_taps(
    touches: Option<Res<Touches>>,
    view: Res<MenuView>,
    boxes: Res<MenuBoxes>,
    mut pointer: ResMut<MenuPointer>,
) {
    let Some(touches) = touches else { return };
    if !view.open {
        return;
    }
    let clicked = |p: &MenuPointer| {
        p.0.iter().any(|e| {
            matches!(
                e,
                MenuPointerEvent::Click(_)
                    | MenuPointerEvent::Step(..)
                    | MenuPointerEvent::Beside(_)
                    | MenuPointerEvent::Spot(_)
            )
        })
    };
    for t in touches.iter_just_released() {
        if !touches.just_pressed(t.id()) || clicked(&pointer) {
            continue;
        }
        if let Some(e) = tap_at(&boxes, t.position()) {
            pointer.0.push(e);
        }
    }
}

/// What a tap at `p` (window px) meets: a value row's arrow, else a row.
pub fn tap_at(boxes: &MenuBoxes, p: Vec2) -> Option<MenuPointerEvent> {
    let inside =
        |r: &[f32; 4]| p.x >= r[0] && p.y >= r[1] && p.x < r[0] + r[2] && p.y < r[1] + r[3];
    if let Some((i, d, _)) = boxes.arrows.iter().find(|(_, _, r)| inside(r)) {
        return Some(MenuPointerEvent::Step(*i, *d));
    }
    boxes
        .rows
        .iter()
        .position(|r| r.as_ref().is_some_and(inside))
        .map(MenuPointerEvent::Click)
        .or_else(|| {
            let (e, at) = boxes.beside.iter().rev().find(|(_, r)| inside(r))?;
            // (A card that is a target as a whole is its own panel.)
            let under = boxes.panels.iter().any(|r| inside(r) && r != at);
            let thing = matches!(e, MenuPointerEvent::Click(_) | MenuPointerEvent::Spot(_));
            (!(thing && under)).then_some(*e)
        })
}

/// Measures [`MenuBoxes`] while the menu is open.
#[allow(clippy::type_complexity, clippy::too_many_arguments)] // Bevy queries
fn measure_menu(
    view: Res<MenuView>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    safe: Option<Res<crate::safe_area::SafeArea>>,
    scale: Option<Res<UiScale>>,
    rows: Query<(&ComputedNode, &UiGlobalTransform, &MenuRow)>,
    arrows: Query<(&ComputedNode, &UiGlobalTransform, &MenuArrow)>,
    scope: Query<(&ComputedNode, &UiGlobalTransform), With<crate::echo_scope::EchoScopeNode>>,
    beside: Query<(&ComputedNode, &UiGlobalTransform, &Beside)>,
    panels: Query<
        (&ComputedNode, &UiGlobalTransform),
        Or<(With<MenuPanel>, With<crate::menu_beside::CompanionPanel>)>,
    >,
    mut boxes: ResMut<MenuBoxes>,
    mut panel: ResMut<MenuPanelBoxes>,
) {
    if !view.open {
        if *boxes != MenuBoxes::default() {
            *boxes = MenuBoxes::default();
        }
        if *panel != MenuPanelBoxes::default() {
            *panel = MenuPanelBoxes::default();
        }
        return;
    }
    let mut on_panel = MenuPanelBoxes {
        rows: vec![None; view.items.len()],
        arrows: Vec::new(),
    };
    let off = crate::safe_area::ui_offset(windows.single().ok(), safe.as_deref());
    let k = scale.map_or(1.0, |s| s.0);
    let rect = |c: &ComputedNode, t: &UiGlobalTransform| {
        let inv = c.inverse_scale_factor();
        // With the scale of a narrow viewport's menu ([`menu_fit`]).
        let scale = Vec2::new(t.matrix2.x_axis.length(), t.matrix2.y_axis.length());
        let size = c.size() * scale * inv * k;
        let min = t.translation * inv * k - size * 0.5 + off;
        [min.x, min.y, size.x, size.y]
    };
    let mut out = MenuBoxes {
        rows: vec![None; view.items.len()],
        arrows: Vec::new(),
        beside: Vec::new(),
        panels: panels
            .iter()
            .filter(|(c, _)| c.size().x > 0.0)
            .map(|(c, t)| rect(c, t))
            .collect(),
        scope: scope
            .iter()
            .find(|(c, _)| view.scope && c.size().x > 0.0)
            .map(|(c, t)| rect(c, t)),
    };
    for (c, t, r) in &rows {
        if c.size().x > 0.0
            && let Some(slot) = out.rows.get_mut(r.0)
        {
            *slot = Some(rect(c, t));
            on_panel.rows[r.0] = Some(target_rect(c, t));
        }
    }
    for (c, t, a) in &arrows {
        if c.size().x > 0.0 {
            out.arrows.push((a.0, a.1, rect(c, t)));
            on_panel.arrows.push((a.0, a.1, target_rect(c, t)));
        }
    }
    out.arrows.sort_by_key(|(i, d, _)| (*i, *d));
    let mut layers = Vec::new();
    for (c, t, b) in &beside {
        if c.size().x > 0.0 {
            layers.push((b.layer, b.what, rect(c, t)));
        }
    }
    layers.sort_by_key(|(l, e, _)| match e {
        MenuPointerEvent::Beside(i) | MenuPointerEvent::Click(i) | MenuPointerEvent::Spot(i) => {
            (*l, *i)
        }
        _ => (*l, 0),
    });
    out.beside = layers.into_iter().map(|(_, e, r)| (e, r)).collect();
    on_panel.arrows.sort_by_key(|(i, d, _)| (*i, *d));
    if *boxes != out {
        *boxes = out;
    }
    if *panel != on_panel {
        *panel = on_panel;
    }
}

/// Input context and menu resources, without drawing (headless tests).
pub struct MenuCorePlugin;

impl Plugin for MenuCorePlugin {
    fn build(&self, app: &mut App) {
        crate::ride_line::plugin(app);
        app.init_resource::<InputContext>()
            .init_resource::<MenuView>()
            .init_resource::<MenuPointer>()
            .init_resource::<MenuTouch>()
            .init_resource::<MenuFit>()
            .add_systems(PreUpdate, update_input_context)
            .add_systems(Update, detect_swipe);
    }
}

/// Decided once per frame, before any Update system: a key that closes the
/// menu (Enter, B) is not seen by the ride in the same frame.
fn update_input_context(
    console: Option<Res<ConsoleState>>,
    view: Res<MenuView>,
    workshop: Option<Res<crate::workshop::WorkshopView>>,
    sharing: Option<Res<crate::sharing::SharingView>>,
    mut context: ResMut<InputContext>,
) {
    let c = InputContext::with_screens(
        console.is_some_and(|c| c.is_open()),
        view.open,
        sharing.is_some_and(|s| s.open),
        workshop.is_some_and(|w| w.open),
    );
    context.set_if_neq(c);
}

/// Draws the menu (Bevy UI).
pub struct MenuPlugin;

impl Plugin for MenuPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<MenuCorePlugin>() {
            app.add_plugins(MenuCorePlugin);
        }
        // The character editor's tiles show renderings (spec §14 Phase 4,
        // 4N).
        if !app.is_plugin_added::<crate::thumbs::ThumbnailPlugin>() {
            app.add_plugins(crate::thumbs::ThumbnailPlugin);
        }
        app.init_resource::<MenuBoxes>()
            .init_resource::<RowPressed>()
            .init_resource::<MenuPanelBoxes>()
            .init_resource::<crate::echo_scope::EchoScope>()
            .add_systems(Startup, spawn_menu)
            .add_systems(
                Update,
                (
                    quick_taps,
                    draw_menu,
                    fit_rows.after(draw_menu),
                    draw_strip,
                    style_menu,
                    crate::menu_beside::draw.after(draw_menu),
                    draw_chart,
                    crate::echo_scope::draw,
                    measure_menu,
                ),
            );
    }
}

/// Text sizes in % of the window height (spec: at least 3 %).
pub(crate) const TITLE_VH: f32 = 6.0;
pub(crate) const ITEM_VH: f32 = 4.2;
pub(crate) const TEXT_VH: f32 = 3.2;
pub const HINT_VH: f32 = 3.0;
/// The emphasised lines (a fingerprint: monospaced, larger than the text).
const EMPHASIS_VH: f32 = 4.0;
/// The loading strip's bar and the room under the strip.
const STRIP_BAR_VH: f32 = 1.2;
const STRIP_MARGIN_VH: f32 = 4.0;

/// The start room's list: the panel, its text sizes, a row's paddings and
/// its picture (vh).
pub const ROOM_LIST_WIDTH_VH: f32 = 54.0;
pub(crate) const LIST_TITLE_VH: f32 = 4.5;
const LIST_LABEL_VH: f32 = 3.7;
const LIST_SECOND_VH: f32 = 2.5;
pub(crate) const LIST_HINT_VH: f32 = 2.6;
pub(crate) const LIST_PANEL_PAD_VH: f32 = 2.0;
const LIST_ROW_PAD_VH: (f32, f32) = (1.4, 0.35);
const LIST_ICON_VH: f32 = 5.0;
const LIST_ICON_GAP_VH: f32 = 1.6;
/// The width of the panel's content (vh).
const LIST_CONTENT_VH: f32 = ROOM_LIST_WIDTH_VH - 2.0 * (LIST_PANEL_PAD_VH + PANEL_BORDER_VH);
/// Characters the second line of a row has room for.
pub const LIST_SECOND_CHARS: usize = ((ROOM_LIST_WIDTH_VH
    - 2.0 * (LIST_PANEL_PAD_VH + PANEL_BORDER_VH + LIST_ROW_PAD_VH.0 + ROW_BORDER_VH)
    - LIST_ICON_VH
    - LIST_ICON_GAP_VH)
    / (ADVANCE_EM * LIST_SECOND_VH)) as usize;

/// The height of a row of the start room's list (vh).
const fn list_row_vh() -> f32 {
    (LIST_LABEL_VH + LIST_SECOND_VH) * LINE_HEIGHT + 2.0 * (LIST_ROW_PAD_VH.1 + ROW_BORDER_VH)
}

/// The chart: bar area, the texts over and under the bars (vh).
const CHART_BAR_VH: f32 = 9.0;
const CHART_TEXT_VH: f32 = 2.4;
const CHART_GAP_VH: f32 = 0.4;

/// Height of a chart (vh): caption, values, bars, labels.
pub fn chart_height_vh(chart: &MenuChart) -> f32 {
    let caption = if chart.caption.is_empty() {
        0.0
    } else {
        TEXT_VH * LINE_HEIGHT + CHART_GAP_VH
    };
    caption + 2.0 * (CHART_TEXT_VH * LINE_HEIGHT + CHART_GAP_VH) + CHART_BAR_VH
}

/// The map's side (vh): as tall as a chart's bars with their texts.
fn map_side_vh() -> f32 {
    2.0 * (CHART_TEXT_VH * LINE_HEIGHT + CHART_GAP_VH) + CHART_BAR_VH
}

/// Height of a map beside (or without) a chart: its caption and picture.
pub fn map_height_vh(map: &MenuMap) -> f32 {
    let caption = if map.caption.is_empty() {
        0.0
    } else {
        TEXT_VH * LINE_HEIGHT + CHART_GAP_VH
    };
    caption + map_side_vh()
}

/// Panel layout in % of the window height (vh). [`page_height_vh`] adds
/// these up; `spawn_menu` / `spawn_rows` use the same numbers.
pub(crate) const PANEL_WIDTH_VH: f32 = 110.0;
/// A grid page's panel is wider (five cells with one-line labels).
const GRID_PANEL_WIDTH_VH: f32 = 150.0;
/// Grid cells: icon size, label size, padding, gaps (vh).
const GRID_ICON_VH: f32 = 8.0;
const GRID_LABEL_VH: f32 = 3.0;
/// The names under rendered pictures (the character's tiles) are smaller:
/// a picture says most of it.
const GRID_THUMB_LABEL_VH: f32 = 2.2;

/// The label size of `grid`'s cells.
fn grid_label_vh(grid: &MenuGrid) -> f32 {
    if grid_thumbs(grid) {
        GRID_THUMB_LABEL_VH
    } else {
        GRID_LABEL_VH
    }
}
const GRID_PAD_VH: f32 = 0.8;
const GRID_GAP_VH: f32 = 1.0;
/// The gap between the cells of a grid row (% of the grid's width).
const GRID_GAP_PCT: f32 = 1.0;
/// Pixels of a cell's icon image.
const GRID_ICON_PX: u32 = 128;
/// … but at most this share of the window width (narrow windows).
pub(crate) const PANEL_MAX_VW: f32 = 94.0;
/// The panel's height budget: the page must fit into it.
pub const PANEL_MAX_VH: f32 = 94.0;
/// The margin of a docked panel from the window's edge (vh).
pub const DOCK_MARGIN_VH: f32 = 2.0;
pub(crate) const PANEL_PAD_X_VH: f32 = 4.0;
pub(crate) const PANEL_PAD_Y_VH: f32 = 2.5;
pub(crate) const PANEL_BORDER_VH: f32 = 0.3;
pub(crate) const PANEL_GAP_VH: f32 = 1.0;
pub(crate) const LIST_GAP_VH: f32 = 0.8;
const LIST_MARGIN_VH: f32 = 0.6;
pub(crate) const ROW_PAD_X_VH: f32 = 2.5;
pub(crate) const ROW_PAD_Y_VH: f32 = 0.7;
pub(crate) const ROW_BORDER_VH: f32 = 0.45;
/// Bevy's default line height, in font sizes.
pub(crate) const LINE_HEIGHT: f32 = 1.2;
/// Advance of every glyph of the UI font (Fira Mono: 600 / 1000 em).
const ADVANCE_EM: f32 = 0.6;

/// Lines `text` takes in a box `width_vh` wide at font size `font_vh`:
/// each paragraph (`\n`) wrapped at word boundaries, as the text layout
/// does with the monospaced UI font; an empty text is one line.
pub fn wrapped_lines(text: &str, width_vh: f32, font_vh: f32) -> usize {
    let cols = ((width_vh / (ADVANCE_EM * font_vh)).floor() as usize).max(1);
    text.split('\n')
        .map(|para| {
            let (mut lines, mut used) = (1, 0usize);
            for word in para.split_whitespace() {
                let mut len = word.chars().count();
                let need = if used == 0 { len } else { used + 1 + len };
                if need <= cols {
                    used = need;
                    continue;
                }
                if used > 0 {
                    lines += 1;
                }
                // A word longer than a line is broken.
                while len > cols {
                    lines += 1;
                    len -= cols;
                }
                used = len;
            }
            lines
        })
        .sum()
}

/// Width of the menu panel's content (vh) in a window of `aspect`
/// (width / height).
pub fn content_width_vh(aspect: f32) -> f32 {
    panel_content_vh(PANEL_WIDTH_VH, aspect)
}

/// The room a panel docked at the right edge ([`MenuView::dock_right`])
/// takes in a `width` × `height` window (logical px), its margin
/// included: what is left of it is free (World → Regions: the globe).
pub fn docked_panel_px(width: f32, height: f32) -> f32 {
    if width <= 0.0 || height <= 0.0 {
        return width.max(0.0);
    }
    let (aspect, scale) = menu_fit(width / height);
    let vh = height / 100.0 * scale;
    ((PANEL_WIDTH_VH.min(PANEL_MAX_VW * aspect) + DOCK_MARGIN_VH) * vh).min(width)
}

/// The room the start room's panels take at the left edge (logical px): the
/// list, and in a wide window the card beside it.
pub fn room_panels_px(width: f32, height: f32) -> f32 {
    let vh = height / 100.0;
    let list = LIST_LEFT_VH + ROOM_LIST_WIDTH_VH;
    let beside = if crate::menu_beside::fits(width / height.max(1.0)) {
        crate::menu_beside::GAP_VH + ROOM_LIST_WIDTH_VH
    } else {
        0.0
    };
    (list + beside) * vh
}

/// The start room's list from the window's left edge (vh).
const LIST_LEFT_VH: f32 = 2.0;

fn panel_content_vh(panel_vh: f32, aspect: f32) -> f32 {
    panel_vh.min(PANEL_MAX_VW * aspect) - 2.0 * (PANEL_PAD_X_VH + PANEL_BORDER_VH)
}

/// The width of the side panel (vh): about a third of a 16:9 window.
pub const SIDE_PANEL_WIDTH_VH: f32 = 72.0;

/// The width of the side panel (vh of the layout, [`menu_fit`]): in a
/// narrow window (a phone upright) nothing has room beside it, so it is as
/// wide as every page and lies at the lower edge, under what it is about.
fn side_panel_vh(aspect: f32) -> f32 {
    if aspect > MENU_MIN_ASPECT {
        SIDE_PANEL_WIDTH_VH
    } else {
        PANEL_WIDTH_VH
    }
}

/// The content width (vh of the layout) of the side panel in a window of
/// `aspect`.
pub fn side_content_width_vh(aspect: f32) -> f32 {
    let aspect = menu_fit(aspect).0;
    panel_content_vh(side_panel_vh(aspect), aspect)
}

/// The width of `view`'s panel (vh): a grid's is wider, the side panel
/// narrower.
fn view_panel_vh(view: &MenuView, aspect: f32) -> f32 {
    if view.list.is_some() {
        ROOM_LIST_WIDTH_VH
    } else if view.side {
        side_panel_vh(aspect)
    } else if view.grid.is_some() || view.calendar.is_some() || view.wide {
        GRID_PANEL_WIDTH_VH
    } else {
        PANEL_WIDTH_VH
    }
}

/// The content width of `view`'s panel (a grid's is wider).
fn view_content_vh(view: &MenuView, aspect: f32) -> f32 {
    panel_content_vh(view_panel_vh(view, aspect), aspect)
}

/// Width of a grid cell (% of the grid's width, its border included).
fn grid_cell_pct(columns: usize) -> f32 {
    let c = columns.max(1) as f32;
    // A hair under the exact share: the layout's rounding must not wrap
    // the last cell of a row onto the next (the editor's five columns
    // showed as four).
    (100.0 - GRID_GAP_PCT * (c - 1.0)) / c - 0.1
}

/// Width of a grid cell (vh, its border included) in content `w` wide.
fn grid_cell_vh(columns: usize, w: f32) -> f32 {
    w * grid_cell_pct(columns) / 100.0
}

/// Whether a grid's cells have pictures (icons, swatches or renderings);
/// named tiles without any are drawn without the picture's room.
fn grid_pictures(grid: &MenuGrid) -> bool {
    grid.cells
        .iter()
        .any(|c| c.icon.is_some() || c.swatch.is_some() || c.thumb.is_some())
}

/// The picture of a rendered grid tile (the character editor's, spec
/// §14 Phase 4, 4N): (width, height) in vh for a thumbnail `aspect`
/// (width / height) – the rendering's own aspect, so the whole picture
/// shows, neither cropped nor stretched.
pub fn thumb_picture_vh(aspect: f32) -> (f32, f32) {
    (GRID_ICON_VH * aspect, GRID_ICON_VH)
}

/// Whether a grid's pictures are renderings of the models (the character
/// editor's tiles).
pub fn grid_thumbs(grid: &MenuGrid) -> bool {
    grid.cells.iter().any(|c| c.thumb.is_some())
}

/// Rows of rendered tiles that still show their names under the pictures:
/// a larger grid of renderings (the 21 hair styles) shows only the
/// pictures, and the page's status line names the focused tile.
pub const THUMB_LABEL_ROWS: usize = 2;

/// Whether the rendered tiles of `grid` show their names (see
/// [`THUMB_LABEL_ROWS`]); always for the other grids.
pub fn grid_labels(grid: &MenuGrid) -> bool {
    !grid_thumbs(grid) || grid.cells.len().div_ceil(grid.columns.max(1)) <= THUMB_LABEL_ROWS
}

/// What a grid cell shows: (the picture's room, its label).
fn cell_parts(grid: &MenuGrid, cell: &GridCell) -> (bool, bool) {
    if !grid_thumbs(grid) {
        return (grid_pictures(grid), true);
    }
    // A grid of renderings: Back and the like are a name only.
    let picture = cell.thumb.is_some() || cell.icon.is_some() || cell.swatch.is_some();
    (picture, !picture || grid_labels(grid))
}

/// Height of a grid (vh) in content `w` wide.
fn grid_height_vh(grid: &MenuGrid, w: f32) -> f32 {
    let cols = grid.columns.max(1);
    let cell = grid_cell_vh(cols, w);
    let label_w = cell - 2.0 * (GRID_PAD_VH + ROW_BORDER_VH);
    grid.cells
        .chunks(cols)
        .map(|row| {
            row.iter()
                .map(|c| {
                    let (picture, label) = cell_parts(grid, c);
                    let lines = if label {
                        wrapped_lines(&c.label, label_w, grid_label_vh(grid)) as f32
                    } else {
                        0.0
                    };
                    (if picture { GRID_ICON_VH } else { 0.0 })
                        + lines * grid_label_vh(grid) * LINE_HEIGHT
                        + 2.0 * (GRID_PAD_VH + ROW_BORDER_VH)
                })
                .fold(0.0, f32::max)
        })
        .sum::<f32>()
        + GRID_GAP_VH * (grid.cells.len().div_ceil(cols).saturating_sub(1)) as f32
}

/// The calendar's sizes (vh): button labels, weekdays, day numbers, the
/// day's band, paddings, gaps, the legend.
const CAL_LABEL_VH: f32 = 3.0;
const CAL_WEEKDAY_VH: f32 = 2.6;
const CAL_NUM_VH: f32 = 3.0;
const CAL_BAND_VH: f32 = 0.9;
const CAL_PAD_VH: f32 = 0.4;
const CAL_BORDER_VH: f32 = 0.3;
const CAL_ROW_GAP_VH: f32 = 0.5;
const CAL_SECTION_GAP_VH: f32 = 0.8;
const CAL_LEGEND_VH: f32 = 2.6;
/// The legend's swatch (vh).
const CAL_SWATCH_VH: (f32, f32) = (2.6, 1.2);

fn cal_button_vh() -> f32 {
    CAL_LABEL_VH * LINE_HEIGHT + 2.0 * (CAL_PAD_VH + CAL_BORDER_VH)
}

fn cal_day_vh() -> f32 {
    CAL_NUM_VH * LINE_HEIGHT + CAL_BAND_VH + 2.0 * (CAL_PAD_VH + CAL_BORDER_VH) + CAL_ROW_GAP_VH
}

/// The legend as one text (for its wrapped height).
fn cal_legend_text(c: &MenuCalendar) -> String {
    c.legend
        .iter()
        .map(|(n, _)| format!("XX {n}"))
        .chain([c.moon_legend.clone()])
        .collect::<Vec<_>>()
        .join("   ")
}

/// Height of a calendar (vh) in content `w` wide: the buttons, the
/// weekdays, six weeks, the time and Back, the legend.
pub fn calendar_height_vh(c: &MenuCalendar, w: f32) -> f32 {
    let weeks = c.days.len().div_ceil(7) as f32;
    let legend =
        wrapped_lines(&cal_legend_text(c), w, CAL_LEGEND_VH) as f32 * CAL_LEGEND_VH * LINE_HEIGHT;
    2.0 * cal_button_vh() + CAL_WEEKDAY_VH * LINE_HEIGHT + weeks * cal_day_vh() - CAL_ROW_GAP_VH
        + legend
        + 4.0 * CAL_SECTION_GAP_VH
}

/// Height of the menu panel for `view` (vh) in a window of `aspect`,
/// showing the first `paragraphs` paragraphs of its text.
pub fn page_height_vh(view: &MenuView, aspect: f32, paragraphs: usize) -> f32 {
    page_height_rows_vh(view, aspect, paragraphs, 0.0)
}

/// [`page_height_vh`] with every row of a list at least `min_row_vh`
/// high (touch mode, spec 3.2.2).
pub fn page_height_rows_vh(
    view: &MenuView,
    aspect: f32,
    paragraphs: usize,
    min_row_vh: f32,
) -> f32 {
    if view.list.is_some() {
        return list_height_vh(view, paragraphs, min_row_vh);
    }
    let w = view_content_vh(view, aspect);
    // Empty status and text lines are hidden (no room, no gap).
    let lines = |s: &str, font: f32| {
        if s.is_empty() {
            -PANEL_GAP_VH
        } else {
            wrapped_lines(s, w, font) as f32 * font * LINE_HEIGHT
        }
    };
    let text = view.text[..paragraphs.min(view.text.len())].join("\n");
    let row_w = w - 2.0 * (ROW_PAD_X_VH + ROW_BORDER_VH);
    let rows: f32 = view
        .items
        .iter()
        .map(|label| {
            (wrapped_lines(label, row_w, ITEM_VH) as f32 * ITEM_VH * LINE_HEIGHT
                + 2.0 * (ROW_PAD_Y_VH + ROW_BORDER_VH))
                .max(min_row_vh)
        })
        .sum();
    let list = match (&view.grid, &view.calendar) {
        (_, Some(c)) => calendar_height_vh(c, w) + 2.0 * LIST_MARGIN_VH,
        (Some(g), _) => grid_height_vh(g, w) + 2.0 * LIST_MARGIN_VH,
        (None, None) => {
            rows + LIST_GAP_VH * view.items.len().saturating_sub(1) as f32 + 2.0 * LIST_MARGIN_VH
        }
    };
    let chart = match (&view.chart, &view.map) {
        (None, None) => 0.0,
        (c, m) => {
            c.as_ref()
                .map_or(0.0, chart_height_vh)
                .max(m.as_ref().map_or(0.0, map_height_vh))
                + PANEL_GAP_VH
        }
    };
    let scope = if view.scope {
        crate::echo_scope::scope_height_vh() + PANEL_GAP_VH
    } else {
        0.0
    };
    let bar = match view.strip {
        Some(MenuStrip { fraction: Some(_) }) => STRIP_BAR_VH + PANEL_GAP_VH,
        _ => 0.0,
    };
    2.0 * (PANEL_PAD_Y_VH + PANEL_BORDER_VH)
        + chart
        + scope
        + bar
        + 4.0 * PANEL_GAP_VH
        + lines(&view.title, TITLE_VH)
        + lines(&view.status, TEXT_VH)
        + lines(&text, TEXT_VH)
        + PANEL_GAP_VH
        + lines(&view.emphasis.join("\n"), EMPHASIS_VH)
        + list
        + lines(&view.hint, HINT_VH)
}

/// The height of a narrow panel of the start room (vh): its title, the
/// status (who rides), a card's large line and text, the rows, the hint.
fn list_height_vh(view: &MenuView, paragraphs: usize, min_row_vh: f32) -> f32 {
    let w = LIST_CONTENT_VH;
    let lines = |s: &str, font: f32| {
        if s.is_empty() {
            0.0
        } else {
            wrapped_lines(s, w, font) as f32 * font * LINE_HEIGHT + PANEL_GAP_VH
        }
    };
    let text = view.text[..paragraphs.min(view.text.len())].join("\n");
    let n = view.items.len();
    2.0 * (PANEL_PAD_Y_VH + PANEL_BORDER_VH)
        + lines(&view.title, LIST_TITLE_VH)
        + lines(&view.status, LIST_HINT_VH)
        + lines(&view.emphasis.join("\n"), EMPHASIS_VH)
        + lines(&text, LIST_HINT_VH)
        + lines(&view.hint, LIST_HINT_VH)
        + 2.0 * LIST_MARGIN_VH
        + n as f32 * list_row_vh().max(min_row_vh)
        + view
            .list
            .iter()
            .flatten()
            .filter(|r| r.second.contains('\n'))
            .count() as f32
            * LIST_SECOND_VH
            * LINE_HEIGHT
        + LIST_GAP_VH * n.saturating_sub(1) as f32
}

/// How many of the page's text paragraphs fit (all of them, if the page
/// fits into [`PANEL_MAX_VH`]): a page too tall for the window drops its
/// description from the end rather than cutting off its last items.
/// The aspect (width / height) the menu lays out in: the default UI
/// camera's viewport when it has one (OCW Studio draws the menu – its
/// trust dialog – into the 3D view between its panels), else the window,
/// else 16:9.
/// The narrowest viewport (width / height) the menu is laid out for: its
/// panel at its full width. A narrower one – a phone in portrait – gets
/// this layout scaled down to its width ([`menu_fit`]).
pub const MENU_MIN_ASPECT: f32 = PANEL_WIDTH_VH / PANEL_MAX_VW;

/// The aspect the menu is laid out for and the scale it is drawn at, in a
/// viewport of `aspect` (width / height). The menu's sizes follow the
/// viewport's height (vh); in a viewport narrower than
/// [`MENU_MIN_ASPECT`] the same sizes would squeeze the text into a
/// narrow panel and push the rows off the screen (a phone in portrait:
/// the title in three lines, *Settings* below the panel). There the menu
/// is laid out as for [`MENU_MIN_ASPECT`] and scaled to the width: every
/// page keeps its layout, rows and all, at any size.
pub fn menu_fit(aspect: f32) -> (f32, f32) {
    if aspect > 0.0 && aspect < MENU_MIN_ASPECT {
        (MENU_MIN_ASPECT, aspect / MENU_MIN_ASPECT)
    } else {
        (aspect, 1.0)
    }
}

pub fn menu_aspect(ui_viewport: Option<(f32, f32)>, window: Option<(f32, f32)>) -> f32 {
    ui_viewport
        .filter(|(w, h)| *w > 0.0 && *h > 0.0)
        .or(window)
        .map_or(16.0 / 9.0, |(w, h)| w / h.max(1.0))
}

pub fn fitted_paragraphs(view: &MenuView, aspect: f32) -> usize {
    fitted_paragraphs_in(view, aspect, PANEL_MAX_VH, 0.0)
}

/// [`fitted_paragraphs`] for a panel `budget_vh` high with rows at least
/// `min_row_vh` high.
fn fitted_paragraphs_in(view: &MenuView, aspect: f32, budget_vh: f32, min_row_vh: f32) -> usize {
    (0..=view.text.len())
        .rev()
        .find(|&k| page_height_rows_vh(view, aspect, k, min_row_vh) <= budget_vh)
        .unwrap_or(0)
}

/// The smallest touch target (logical px – CSS px in the browser): spec
/// 3.2.2 *Touch mode*, 48 px (about 9 mm on a phone; 44 px is the bare
/// minimum).
pub const TOUCH_TARGET_PX: f32 = 48.0;

/// The most items a menu page shows (the ten-foot rule, spec 3.2.1; the
/// shared model's `MAX_ITEMS`).
pub const MENU_MAX_ITEMS: usize = 7;

/// Touch mode for the menu (spec 3.2.2): every row of a list at least
/// [`TOUCH_TARGET_PX`] high, lists paged earlier where the window is
/// short. Set every frame by the shared UI (`ocw_ui::touch`: the setting
/// `controls.touch`, *auto* on a touch device).
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MenuTouch(pub bool);

/// How the open page is laid out this frame ([`page_fit`]), and in touch
/// mode how many finger-sized items a page has room for ([`touch_room`];
/// `None`: touch mode off, or room for [`MENU_MAX_ITEMS`]) – the shared
/// menu pages its lists by it (`Menu::set_room`). Written by the
/// renderer.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct MenuFit {
    pub page: PageFit,
    pub room: Option<usize>,
}

/// A page's layout: how many paragraphs of its text show, the least height
/// of its list's rows (vh of the layout; 0: as high as their text) and the
/// panel's height budget (vh of the layout).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageFit {
    pub paragraphs: usize,
    pub row_vh: f32,
    pub budget_vh: f32,
}

impl Default for PageFit {
    fn default() -> Self {
        Self {
            paragraphs: 0,
            row_vh: 0.0,
            budget_vh: PANEL_MAX_VH,
        }
    }
}

/// A row [`TOUCH_TARGET_PX`] high in a viewport `height_px` high, in vh
/// of the menu's layout (drawn at `scale`, [`menu_fit`]).
pub fn touch_row_vh(height_px: f32, scale: f32) -> f32 {
    TOUCH_TARGET_PX * 100.0 / (height_px * scale).max(1.0)
}

/// The panel's height budget (vh of the layout): 94 % of the viewport's
/// height. A narrow viewport's menu is drawn scaled down to its width
/// ([`menu_fit`]): in touch mode it may then use the whole height the
/// scaled panel leaves free (a phone in portrait) – the ten-foot layout
/// keeps its desktop height.
pub fn panel_budget_vh(scale: f32, touch: bool) -> f32 {
    if touch && scale > 0.0 && scale < 1.0 {
        PANEL_MAX_VH / scale
    } else {
        PANEL_MAX_VH
    }
}

/// How `view` is laid out in a viewport of `aspect` (as laid out, after
/// [`menu_fit`]), drawn at `scale`, `height_px` high. Without touch mode
/// (and for grids and the calendar, whose cells are larger) as before: the
/// description paragraphs that fit. In touch mode a list's rows are at
/// least [`TOUCH_TARGET_PX`] high: the description drops paragraphs from
/// its end first; a page that still does not fit gets rows as high as fit
/// (never lower than their text) – the model pages by [`touch_room`], so
/// that is only the fallback of a very short window.
pub fn page_fit(view: &MenuView, aspect: f32, scale: f32, height_px: f32, touch: bool) -> PageFit {
    let list = view.grid.is_none() && view.calendar.is_none() && !view.items.is_empty();
    if !touch || !list {
        return PageFit {
            paragraphs: fitted_paragraphs(view, aspect),
            row_vh: 0.0,
            budget_vh: PANEL_MAX_VH,
        };
    }
    let budget_vh = panel_budget_vh(scale, true);
    let t = touch_row_vh(height_px, scale);
    let fits = |k: usize, r: f32| page_height_rows_vh(view, aspect, k, r) <= budget_vh;
    if let Some(paragraphs) = (0..=view.text.len()).rev().find(|&k| fits(k, t)) {
        return PageFit {
            paragraphs,
            row_vh: t,
            budget_vh,
        };
    }
    // The tallest rows that fit without the text.
    let (mut lo, mut hi) = (0.0_f32, t);
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        if fits(0, mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    PageFit {
        paragraphs: 0,
        row_vh: lo,
        budget_vh,
    }
}

/// How many finger-sized items (one line each, [`TOUCH_TARGET_PX`] high)
/// a page with `view`'s title, status and hint – without its description
/// – has room for in a viewport of `aspect`, drawn at `scale`, `height_px`
/// high; `None` when the ten-foot rule's [`MENU_MAX_ITEMS`] fit. At least
/// one.
pub fn touch_room(view: &MenuView, aspect: f32, scale: f32, height_px: f32) -> Option<usize> {
    let t = touch_row_vh(height_px, scale);
    let budget = panel_budget_vh(scale, true);
    let mut v = MenuView {
        open: true,
        title: view.title.clone(),
        status: view.status.clone(),
        hint: view.hint.clone(),
        side: view.side,
        list: view.list.as_ref().map(|_| Vec::new()),
        ..Default::default()
    };
    let n = (1..=MENU_MAX_ITEMS).rev().find(|&n| {
        v.items = vec!["Back".to_string(); n];
        page_height_rows_vh(&v, aspect, 0, t) <= budget
    });
    match n {
        Some(n) if n >= MENU_MAX_ITEMS => None,
        Some(n) => Some(n),
        None => Some(1),
    }
}

/// The menu's viewport in logical px: the default UI camera's when it has
/// one, else the window's (see [`menu_aspect`]).
fn menu_viewport(
    ui_viewport: Option<(f32, f32)>,
    window: Option<(f32, f32)>,
) -> Option<(f32, f32)> {
    ui_viewport.filter(|(w, h)| *w > 0.0 && *h > 0.0).or(window)
}

/// The rows of a list as high as the page's [`PageFit`] says (touch mode:
/// a finger high); a value row's ‹ › arrows as high as their row.
fn fit_rows(
    fit: Res<MenuFit>,
    mut rows: Query<&mut Node, With<MenuRow>>,
    mut arrows: Query<&mut Node, (With<MenuArrow>, Without<MenuRow>)>,
) {
    let min = if fit.page.row_vh > 0.0 {
        vh(fit.page.row_vh)
    } else {
        Val::Auto
    };
    for mut n in &mut rows {
        if n.min_height != min {
            n.min_height = min;
        }
    }
    let stretch = if fit.page.row_vh > 0.0 {
        AlignSelf::Stretch
    } else {
        AlignSelf::Auto
    };
    for mut n in &mut arrows {
        if n.align_self != stretch {
            n.align_self = stretch;
            n.align_items = AlignItems::Center;
        }
    }
}

pub(crate) const PANEL: Color = Color::srgba(0.02, 0.03, 0.05, 0.88);
pub(crate) const ROW: Color = Color::srgba(1.0, 1.0, 1.0, 0.07);
pub(crate) const ROW_FOCUSED: Color = Color::srgba(1.0, 0.78, 0.24, 0.22);
pub const FOCUS: Color = Color::srgb(1.0, 0.78, 0.24);
pub(crate) const TEXT: Color = Color::WHITE;
pub(crate) const DIM: Color = Color::srgb(0.78, 0.8, 0.84);
/// The text of a dimmed row (it does nothing).
const DISABLED: Color = Color::srgba(1.0, 1.0, 1.0, 0.42);
/// The frame of a grid's current choice.
const MARKED: Color = Color::srgba(1.0, 1.0, 1.0, 0.55);
/// A chart's bars (the best one is drawn in the focus colour).
const CHART_BAR: Color = Color::srgb(0.45, 0.68, 0.95);

/// The menu's layer, above the HUD and the junction overlay …
const MENU_Z: i32 = 100;
/// … and over a ride's cover (`ocw_ui::start_cover`: three below).
const OVER_COVER_Z: i32 = i32::MAX - 7;

#[derive(Component)]
pub(crate) struct MenuRoot;
/// The highlighted cursor letter of a text field typed into in place
/// (tests).
#[derive(Component)]
pub struct MenuCursorLetter;
#[derive(Component)]
pub(crate) struct MenuTitle;
#[derive(Component)]
struct MenuStatus;
#[derive(Component)]
struct MenuText;
#[derive(Component)]
struct MenuEmphasis;
#[derive(Component)]
struct MenuList;
#[derive(Component)]
struct MenuHint;
/// The loading strip's bar and its filled part.
#[derive(Component)]
struct MenuStripBar;
#[derive(Component)]
struct MenuStripFill;
#[derive(Component)]
struct MenuRow(usize);
/// A target beside the panel, and what a click there means.
#[derive(Component)]
pub(crate) struct Beside {
    pub what: MenuPointerEvent,
    /// What lies on what: a thing (0), the companion, its rows (2).
    pub layer: u8,
}
/// A grid cell's current-choice frame.
#[derive(Component)]
struct Marked(bool);
#[derive(Component)]
pub(crate) struct MenuPanel;
/// The chart's container (empty and hidden without a chart).
#[derive(Component)]
struct MenuChartNode;
/// A bar of the chart (tests).
#[derive(Component)]
pub struct MenuChartBar;
/// The ride map's picture (tests).
#[derive(Component)]
pub struct MenuMapImage;

pub(crate) fn font(vh: f32) -> TextFont {
    TextFont {
        font_size: FontSize::Vh(vh),
        ..default()
    }
}

fn spawn_menu(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.45)),
            GlobalZIndex(MENU_Z),
            MenuRoot,
            crate::junction_clear::OpenedOverRide,
            // Also over the workshop's scene: the start room's pages, and a
            // menu opened there has the input (spec 3.2.8).
            crate::workshop::KeepInWorkshop,
            // The veil over the ride stays see-through with high contrast.
            crate::access::AccessExempt,
        ))
        .observe(
            |click: On<PointerClick>, mut pointer: ResMut<MenuPointer>| {
                if click.button == PointerButton::Secondary {
                    pointer.0.push(MenuPointerEvent::Back);
                }
            },
        )
        .with_children(|root| {
            root.spawn((
                Node {
                    width: vh(PANEL_WIDTH_VH),
                    max_width: vw(PANEL_MAX_VW),
                    max_height: vh(PANEL_MAX_VH),
                    padding: UiRect::axes(vh(PANEL_PAD_X_VH), vh(PANEL_PAD_Y_VH)),
                    flex_direction: FlexDirection::Column,
                    row_gap: vh(PANEL_GAP_VH),
                    border: UiRect::all(vh(PANEL_BORDER_VH)),
                    border_radius: BorderRadius::all(vh(1.5)),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(Color::srgba(1.0, 1.0, 1.0, 0.25)),
                MenuPanel,
            ))
            .with_children(|panel| {
                panel.spawn((
                    Text::new(""),
                    crate::font::heading(FontSize::Vh(TITLE_VH)),
                    TextColor(TEXT),
                    MenuTitle,
                ));
                panel.spawn((
                    Node {
                        display: Display::None,
                        ..default()
                    },
                    Text::new(""),
                    font(TEXT_VH),
                    TextColor(FOCUS),
                    MenuStatus,
                ));
                panel.spawn((
                    Node {
                        display: Display::None,
                        ..default()
                    },
                    Text::new(""),
                    font(EMPHASIS_VH),
                    TextColor(TEXT),
                    MenuEmphasis,
                ));
                panel.spawn((
                    Node {
                        display: Display::None,
                        ..default()
                    },
                    Text::new(""),
                    font(TEXT_VH),
                    TextColor(DIM),
                    MenuText,
                ));
                panel
                    .spawn((
                        Node {
                            display: Display::None,
                            width: percent(100),
                            height: vh(STRIP_BAR_VH),
                            border_radius: BorderRadius::all(vh(0.5 * STRIP_BAR_VH)),
                            ..default()
                        },
                        BackgroundColor(ROW),
                        MenuStripBar,
                    ))
                    .with_child((
                        Node {
                            width: percent(0),
                            height: percent(100),
                            border_radius: BorderRadius::all(vh(0.5 * STRIP_BAR_VH)),
                            ..default()
                        },
                        BackgroundColor(FOCUS),
                        MenuStripFill,
                    ));
                panel.spawn((
                    Node {
                        display: Display::None,
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::FlexStart,
                        column_gap: vh(2.0 * PANEL_GAP_VH),
                        ..default()
                    },
                    MenuChartNode,
                ));
                // The echo test page's meters (spec 7.1.14).
                crate::echo_scope::spawn(panel, &mut images);
                panel.spawn((
                    Node {
                        flex_direction: FlexDirection::Column,
                        row_gap: vh(LIST_GAP_VH),
                        margin: UiRect::vertical(vh(LIST_MARGIN_VH)),
                        ..default()
                    },
                    MenuList,
                ));
                panel.spawn((Text::new(""), font(HINT_VH), TextColor(DIM), MenuHint));
            });
        });
}

/// "Clouds:  < 60 % >" → ("Clouds:  ", "60 %"): a value row's parts.
pub fn split_value(label: &str) -> Option<(&str, &str)> {
    let at = label.find(":  < ")?;
    let value = label[at + 5..].strip_suffix(" >")?;
    Some((&label[..at + 3], value))
}

/// A label cut around its cursor letter at character `at`: before, the
/// letter, after – spaces as no-break spaces, so the parts keep them at
/// their ends (`None`: no character there).
pub fn cursor_parts(label: &str, at: usize) -> Option<(String, String, String)> {
    let nb = |s: String| s.replace(' ', "\u{a0}");
    let chars: Vec<char> = label.chars().collect();
    let letter = *chars.get(at)?;
    Some((
        nb(chars[..at].iter().collect()),
        nb(letter.to_string()),
        nb(chars[at + 1..].iter().collect()),
    ))
}

fn hover_and_click(row: &mut EntityCommands, i: usize, label: &str) {
    let label = label.to_owned();
    row.observe(|_: On<PointerPress>, mut pressed: ResMut<RowPressed>| {
        pressed.0 = true;
    })
    .observe(
        move |_: On<PointerOver>, mut pointer: ResMut<MenuPointer>| {
            pointer.0.push(MenuPointerEvent::Hover(i));
        },
    )
    .observe(
        move |click: On<PointerClick>, view: Res<MenuView>, mut pointer: ResMut<MenuPointer>| {
            if click.button != PointerButton::Primary {
                return;
            }
            // A cell without its own item keeps its place.
            let now = if view.items.get(i).is_some() || !label.is_empty() {
                row_now(&label, i, &view.items)
            } else {
                Some(i)
            };
            if let Some(i) = now {
                pointer.0.push(MenuPointerEvent::Click(i));
            }
        },
    );
}

/// A value row's ‹ or › arrow: its own pointer target (the row's click
/// does not also fire).
fn spawn_arrow(r: &mut ChildSpawnerCommands, i: usize, dir: i8) {
    r.spawn((
        Node {
            padding: UiRect::horizontal(vh(0.4)),
            ..default()
        },
        MenuArrow(i, dir),
        children![(
            Text::new(if dir < 0 { "<" } else { ">" }),
            font(ITEM_VH),
            TextColor(FOCUS)
        )],
    ))
    .observe(
        move |mut click: On<PointerClick>, mut pointer: ResMut<MenuPointer>| {
            if click.button == PointerButton::Primary {
                click.propagate(false);
                pointer.0.push(MenuPointerEvent::Step(i, dir));
            }
        },
    );
}

fn spawn_rows(
    commands: &mut Commands,
    list: Entity,
    view: &MenuView,
    unicorn: Option<Handle<Image>>,
    speaker: Option<Handle<Image>>,
) {
    commands.entity(list).despawn_children();
    commands.entity(list).with_children(|l| {
        for (i, label) in view.items.iter().enumerate() {
            let color = TextColor(if view.is_dimmed(i) { DISABLED } else { TEXT });
            let mark = view.mark(i).cloned().unwrap_or_default();
            let mut row = l.spawn((
                Node {
                    padding: UiRect::axes(vh(ROW_PAD_X_VH), vh(ROW_PAD_Y_VH)),
                    border: UiRect::all(vh(ROW_BORDER_VH)),
                    border_radius: BorderRadius::all(vh(1.0)),
                    align_items: AlignItems::Center,
                    ..default()
                },
                BackgroundColor(ROW),
                BorderColor::all(Color::NONE),
                MenuRow(i),
            ));
            row.with_children(|r| {
                if mark.echo
                    && let Some(icon) = &speaker
                {
                    r.spawn((
                        Node {
                            width: vh(UNICORN_MARK_VH.1),
                            height: vh(UNICORN_MARK_VH.1),
                            margin: UiRect::right(vh(0.8)),
                            ..default()
                        },
                        ImageNode::new(icon.clone()),
                        MenuEchoMark,
                    ));
                }
                if mark.unicorn {
                    r.spawn((
                        Node {
                            width: vh(UNICORN_MARK_VH.0),
                            height: vh(UNICORN_MARK_VH.1),
                            margin: UiRect::right(vh(0.8)),
                            ..default()
                        },
                        unicorn.clone().map(ImageNode::new).unwrap_or_default(),
                        MenuUnicornMark,
                    ));
                }
                match split_value(label) {
                    // A value row: the arrows are their own targets.
                    Some((name, value)) => {
                        r.spawn((Text::new(name), font(ITEM_VH), color));
                        spawn_arrow(r, i, -1);
                        r.spawn((Text::new(format!(" {value} ")), font(ITEM_VH), color));
                        spawn_arrow(r, i, 1);
                    }
                    None => match mark.cursor.and_then(|at| cursor_parts(label, at)) {
                        // A text field typed into in place: the cursor
                        // letter on the focus colour.
                        Some((before, letter, after)) => {
                            r.spawn((Text::new(before), font(ITEM_VH), color));
                            r.spawn((
                                Text::new(letter),
                                font(ITEM_VH),
                                TextColor(PANEL.with_alpha(1.0)),
                                BackgroundColor(FOCUS),
                                MenuCursorLetter,
                            ));
                            r.spawn((Text::new(after), font(ITEM_VH), color));
                        }
                        None => {
                            r.spawn((Text::new(label.clone()), font(ITEM_VH), color));
                        }
                    },
                }
                if let Some((icon, rgb)) = &mark.dot {
                    r.spawn((
                        Text::new(format!("  {icon}")),
                        font(ITEM_VH),
                        TextColor(Color::srgb(rgb[0], rgb[1], rgb[2])),
                        MenuDotMark,
                    ));
                }
            });
            hover_and_click(&mut row, i, view.items.get(i).map_or("", String::as_str));
        }
    });
}

/// The rows of the start room's list: picture, label, second line. A click
/// or tap counts on the whole row.
fn spawn_list(
    commands: &mut Commands,
    list: Entity,
    view: &MenuView,
    cache: &mut crate::room_icons::RowImages,
    images: &mut Assets<Image>,
) {
    let rows = view.list.as_deref().unwrap_or_default();
    commands.entity(list).despawn_children();
    commands.entity(list).with_children(|l| {
        for (i, label) in view.items.iter().enumerate() {
            let row = rows.get(i).cloned().unwrap_or_default();
            let mut node = l.spawn((list_row_node(), MenuRow(i), Marked(row.mark)));
            node.with_children(|r| list_row(r, label, &row, cache, images));
            hover_and_click(&mut node, i, label);
        }
    });
}

/// A row's box in the start room's narrow panels.
pub(crate) fn list_row_node() -> impl Bundle {
    (
        Node {
            padding: UiRect::axes(vh(LIST_ROW_PAD_VH.0), vh(LIST_ROW_PAD_VH.1)),
            border: UiRect::all(vh(ROW_BORDER_VH)),
            border_radius: BorderRadius::all(vh(1.0)),
            align_items: AlignItems::Center,
            column_gap: vh(LIST_ICON_GAP_VH),
            ..default()
        },
        BackgroundColor(ROW),
        BorderColor::all(Color::NONE),
    )
}

/// What is in it.
pub(crate) fn list_row(
    r: &mut ChildSpawnerCommands,
    label: &str,
    row: &ListRow,
    cache: &mut crate::room_icons::RowImages,
    images: &mut Assets<Image>,
) {
    let colour = match (row.mark, row.grey) {
        (true, _) => FOCUS,
        (_, true) => DISABLED,
        _ => TEXT,
    };
    let mut picture = r.spawn(Node {
        width: vh(LIST_ICON_VH),
        height: vh(LIST_ICON_VH),
        flex_shrink: 0.0,
        ..default()
    });
    if let Some(icon) = row.icon {
        picture.insert(
            ImageNode::new(crate::room_icons::cached(icon, cache, images)).with_color(colour),
        );
    }
    // A name from outside is as wide as it is: it ends at the row's edge.
    r.spawn(Node {
        flex_direction: FlexDirection::Column,
        flex_grow: 1.0,
        flex_basis: px(0),
        min_width: px(0),
        overflow: Overflow::clip_x(),
        ..default()
    })
    .with_children(|t| {
        t.spawn((
            Text::new(label.to_owned()),
            crate::font::heading(FontSize::Vh(LIST_LABEL_VH)),
            TextColor(colour),
            bevy::text::TextLayout::no_wrap(),
        ));
        if !row.second.is_empty() {
            t.spawn((
                Text::new(row.second.clone()),
                font(LIST_SECOND_VH),
                TextColor(DIM),
                bevy::text::TextLayout::no_wrap(),
                MenuSecond,
            ));
        }
    });
}

/// The second line of a row of the start room's list (tests).
#[derive(Component)]
pub struct MenuSecond;

type IconCache = std::collections::HashMap<ocw_weather::icon::Icon, Handle<Image>>;

/// The icon of a grid cell as an image (drawn once per icon).
fn icon_image(
    icon: ocw_weather::icon::Icon,
    cache: &mut IconCache,
    images: &mut Assets<Image>,
) -> Handle<Image> {
    use bevy::asset::RenderAssetUsages;
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
    cache
        .entry(icon)
        .or_insert_with(|| {
            images.add(Image::new(
                Extent3d {
                    width: GRID_ICON_PX,
                    height: GRID_ICON_PX,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                ocw_weather::icon::rgba(icon, GRID_ICON_PX),
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
            ))
        })
        .clone()
}

fn spawn_grid(
    commands: &mut Commands,
    list: Entity,
    view: &MenuView,
    grid: &MenuGrid,
    icons: &mut IconCache,
    images: &mut Assets<Image>,
    mut thumbs: Option<&mut crate::thumbs::Thumbnails>,
) {
    let cell_pct = grid_cell_pct(grid.columns);
    let label_vh = grid_label_vh(grid);
    commands.entity(list).despawn_children();
    commands.entity(list).with_children(|l| {
        for (i, cell) in grid.cells.iter().enumerate() {
            let dimmed = view.is_dimmed(i);
            let color = TextColor(if dimmed { DISABLED } else { TEXT });
            let mut node = l.spawn((
                Node {
                    width: Val::Percent(cell_pct),
                    // Never wider than its share (a long word would
                    // push the row's last cell onto the next row).
                    min_width: Val::ZERO,
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    padding: UiRect::all(vh(GRID_PAD_VH)),
                    border: UiRect::all(vh(ROW_BORDER_VH)),
                    border_radius: BorderRadius::all(vh(1.0)),
                    ..default()
                },
                BackgroundColor(ROW),
                BorderColor::all(Color::NONE),
                MenuRow(i),
                Marked(cell.marked),
            ));
            let (picture, label) = cell_parts(grid, cell);
            let thumb = match (cell.thumb.as_ref(), thumbs.as_mut()) {
                (Some(k), Some(t)) => Some((k.aspect(), t.image(k, images))),
                _ => None,
            };
            node.with_children(|c| {
                if !picture {
                    c.spawn((
                        Text::new(cell.label.clone()),
                        font(label_vh),
                        color,
                        TextLayout::justify(Justify::Center),
                    ));
                    return;
                }
                let mut icon = c.spawn(Node {
                    width: vh(GRID_ICON_VH),
                    height: vh(GRID_ICON_VH),
                    ..default()
                });
                if let Some((aspect, img)) = thumb {
                    // The rendering (square for the character's tiles),
                    // on a dark ground until it has been drawn.
                    icon.insert((
                        ImageNode::new(img),
                        BackgroundColor(Color::srgb(0.16, 0.16, 0.17)),
                    ));
                    let (w, h) = thumb_picture_vh(aspect);
                    icon.entry::<Node>().and_modify(move |mut n| {
                        n.width = vh(w);
                        n.height = vh(h);
                        n.border_radius = BorderRadius::all(vh(0.6));
                    });
                } else if let Some(ic) = cell.icon {
                    let mut img = ImageNode::new(icon_image(ic, icons, images));
                    if dimmed {
                        img.color = Color::srgba(1.0, 1.0, 1.0, 0.45);
                    }
                    icon.insert(img);
                } else if let Some([r, g, b]) = cell.swatch {
                    icon.insert((
                        BackgroundColor(Color::srgb_u8(r, g, b)),
                        BorderColor::all(Color::srgba(1.0, 1.0, 1.0, 0.6)),
                    ));
                    icon.entry::<Node>().and_modify(|mut n| {
                        n.border = UiRect::all(vh(0.3));
                        n.border_radius = BorderRadius::all(vh(GRID_ICON_VH / 2.0));
                    });
                }
                if label {
                    c.spawn((
                        Text::new(cell.label.clone()),
                        font(label_vh),
                        color,
                        TextLayout::justify(Justify::Center),
                    ));
                }
            });
            hover_and_click(&mut node, i, view.items.get(i).map_or("", String::as_str));
        }
    });
}

/// The calendar (spec §14 Phase 9 S9a): the buttons over the grid, the
/// weekdays, the days with their bands and moon phases, the time stepper
/// and Back, the legend. Items keep their indices (days 0 – 41, then the
/// buttons, the time, Back), so focus and pointer work as on any page.
fn spawn_calendar(commands: &mut Commands, list: Entity, view: &MenuView, c: &MenuCalendar) {
    let cell_pct = grid_cell_pct(7);
    let days = c.days.len();
    let row = |gap: f32| Node {
        flex_direction: FlexDirection::Row,
        column_gap: Val::Percent(GRID_GAP_PCT),
        margin: UiRect::bottom(vh(gap)),
        ..default()
    };
    let cell = |width: f32| Node {
        width: Val::Percent(width),
        flex_direction: FlexDirection::Column,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::Center,
        padding: UiRect::all(vh(CAL_PAD_VH)),
        border: UiRect::all(vh(CAL_BORDER_VH)),
        border_radius: BorderRadius::all(vh(0.8)),
        ..default()
    };
    let colour = |i: usize| TextColor(if view.is_dimmed(i) { DISABLED } else { TEXT });
    commands.entity(list).despawn_children();
    commands.entity(list).with_children(|l| {
        // The buttons over the grid.
        l.spawn(row(CAL_SECTION_GAP_VH)).with_children(|r| {
            for k in 0..CALENDAR_BUTTONS {
                let i = days + k;
                let label = c.controls.get(k).cloned().unwrap_or_default();
                let mut b = r.spawn((
                    cell(cell_pct),
                    BackgroundColor(ROW),
                    BorderColor::all(Color::NONE),
                    MenuRow(i),
                ));
                b.with_children(|b| {
                    b.spawn((Text::new(label), font(CAL_LABEL_VH), colour(i)));
                });
                hover_and_click(&mut b, i, view.items.get(i).map_or("", String::as_str));
            }
        });
        // The weekdays.
        l.spawn(row(CAL_ROW_GAP_VH)).with_children(|r| {
            for wd in &c.weekdays {
                r.spawn(Node {
                    width: Val::Percent(cell_pct),
                    justify_content: JustifyContent::Center,
                    ..default()
                })
                .with_children(|n| {
                    n.spawn((Text::new(wd.clone()), font(CAL_WEEKDAY_VH), TextColor(DIM)));
                });
            }
        });
        // Six weeks.
        for week in 0..days.div_ceil(7) {
            l.spawn(row(CAL_ROW_GAP_VH)).with_children(|r| {
                for i in week * 7..(week * 7 + 7).min(days) {
                    let d = &c.days[i];
                    let mut n = r.spawn((
                        cell(cell_pct),
                        BackgroundColor(ROW),
                        BorderColor::all(Color::NONE),
                        MenuRow(i),
                        Marked(d.selected),
                    ));
                    n.with_children(|n| {
                        let num = if d.today {
                            FOCUS
                        } else if d.outside || view.is_dimmed(i) {
                            DISABLED
                        } else {
                            TEXT
                        };
                        n.spawn(Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Row,
                            justify_content: JustifyContent::SpaceBetween,
                            padding: UiRect::horizontal(vh(0.6)),
                            // Today: underlined as well as coloured.
                            border: UiRect::bottom(vh(if d.today { 0.3 } else { 0.0 })),
                            ..default()
                        })
                        .insert(BorderColor::all(FOCUS))
                        .with_children(|t| {
                            t.spawn((Text::new(d.label.clone()), font(CAL_NUM_VH), TextColor(num)));
                            t.spawn((
                                Text::new(d.moon.clone().unwrap_or_default()),
                                font(CAL_NUM_VH),
                                TextColor(if d.outside { DISABLED } else { DIM }),
                                CalendarMoon,
                            ));
                        });
                        let band = d.band.map_or(Color::NONE, |b| {
                            let a = if d.outside { 0.45 } else { 1.0 };
                            Color::srgba(b[0], b[1], b[2], a)
                        });
                        n.spawn((
                            Node {
                                width: Val::Percent(100.0),
                                height: vh(CAL_BAND_VH),
                                border_radius: BorderRadius::all(vh(0.3)),
                                ..default()
                            },
                            BackgroundColor(band),
                            CalendarBand,
                        ));
                    });
                    hover_and_click(&mut n, i, view.items.get(i).map_or("", String::as_str));
                }
            });
        }
        // Under the grid: the time stepper (columns 0 – 2), Select (3 – 5:
        // the date picker's OK, framed and in the focus colour while it
        // may set the date) and Back (6).
        l.spawn(row(CAL_SECTION_GAP_VH)).with_children(|r| {
            let time = days + CALENDAR_BUTTONS;
            let select = time + CALENDAR_SELECT;
            for (i, width) in [
                (time, 3.0 * cell_pct + 2.0 * GRID_GAP_PCT),
                (select, 3.0 * cell_pct + 2.0 * GRID_GAP_PCT),
                (time + 2, cell_pct),
            ] {
                let label = c.controls.get(i - days).cloned().unwrap_or_default();
                let primary = i == select && !view.is_dimmed(i);
                let mut b = r.spawn((
                    Node {
                        flex_direction: FlexDirection::Row,
                        ..cell(width)
                    },
                    BackgroundColor(ROW),
                    BorderColor::all(Color::NONE),
                    MenuRow(i),
                    Marked(primary),
                ));
                let colour = |i: usize| {
                    if primary { TextColor(FOCUS) } else { colour(i) }
                };
                b.with_children(|b| match split_value(&label) {
                    Some((name, value)) => {
                        b.spawn((Text::new(name), font(CAL_LABEL_VH), colour(i)));
                        spawn_arrow(b, i, -1);
                        b.spawn((
                            Text::new(format!(" {value} ")),
                            font(CAL_LABEL_VH),
                            colour(i),
                        ));
                        spawn_arrow(b, i, 1);
                    }
                    None => {
                        b.spawn((Text::new(label), font(CAL_LABEL_VH), colour(i)));
                    }
                });
                hover_and_click(&mut b, i, view.items.get(i).map_or("", String::as_str));
            }
        });
        // The legend: the bands, the moon.
        l.spawn(Node {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            align_items: AlignItems::Center,
            column_gap: vh(1.6),
            ..default()
        })
        .with_children(|r| {
            for (name, rgb) in &c.legend {
                r.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: vh(0.6),
                    ..default()
                })
                .with_children(|e| {
                    e.spawn((
                        Node {
                            width: vh(CAL_SWATCH_VH.0),
                            height: vh(CAL_SWATCH_VH.1),
                            border_radius: BorderRadius::all(vh(0.3)),
                            ..default()
                        },
                        BackgroundColor(Color::srgb(rgb[0], rgb[1], rgb[2])),
                    ));
                    e.spawn((Text::new(name.clone()), font(CAL_LEGEND_VH), TextColor(DIM)));
                });
            }
            r.spawn((
                Text::new(c.moon_legend.clone()),
                font(CAL_LEGEND_VH),
                TextColor(DIM),
            ));
        });
    });
}

/// A calendar day's band (tests).
#[derive(Component)]
pub struct CalendarBand;
/// A calendar day's moon glyph (tests).
#[derive(Component)]
pub struct CalendarMoon;

/// The page's layout key: rows are respawned only when it changes, not on
/// every focus move or status update.
type PageKey = (
    Option<Vec<ListRow>>,
    String,
    Vec<String>,
    Vec<bool>,
    Option<MenuGrid>,
    Vec<RowMark>,
    Option<MenuCalendar>,
);

/// The unicorn before a rider list item (spec §14 Phase 13E).
#[derive(Component)]
pub struct MenuUnicornMark;

/// The speaker before the own Echo rider's list item (spec 7 *Echo bot*).
#[derive(Component)]
pub struct MenuEchoMark;

/// The damage dot after a rider list item (spec §14 Phase 12F).
#[derive(Component)]
pub struct MenuDotMark;

/// The unicorn marker's picture (the impostor's, `unicorn::impostor_image`).
fn unicorn_mark(images: &mut Assets<Image>) -> Handle<Image> {
    use bevy::asset::RenderAssetUsages;
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
    let (w, h) = crate::unicorn::IMPOSTOR_PX;
    images.add(Image::new(
        Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        crate::unicorn::impostor_image()
            .into_iter()
            .flatten()
            .collect(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    ))
}

/// The list's and the panel's nodes, disjoint from the root's and the
/// texts' (`Node` is borrowed mutably by several queries).
type ListFilter = (
    With<MenuList>,
    Without<MenuRoot>,
    Without<MenuTitle>,
    Without<MenuStatus>,
    Without<MenuText>,
    Without<MenuEmphasis>,
);
type PanelFilter = (
    With<MenuPanel>,
    Without<MenuRoot>,
    Without<MenuTitle>,
    Without<MenuList>,
    Without<MenuStatus>,
    Without<MenuText>,
    Without<MenuEmphasis>,
);

#[allow(clippy::too_many_arguments, clippy::type_complexity)] // a Bevy system
fn draw_menu(
    mut commands: Commands,
    view: Res<MenuView>,
    mut page: Local<Option<PageKey>>,
    mut root: Query<(&mut Node, &mut BackgroundColor), With<MenuRoot>>,
    mut list: Query<(Entity, &mut Node), ListFilter>,
    mut panel: Query<&mut Node, PanelFilter>,
    mut rows: Query<
        (
            Ref<MenuRow>,
            &mut BackgroundColor,
            &mut BorderColor,
            Option<&Marked>,
        ),
        Without<MenuRoot>,
    >,
    (mut images, mut icons, mut unicorn, mut thumbs, speaker, mut row_images): (
        ResMut<Assets<Image>>,
        Local<std::collections::HashMap<ocw_weather::icon::Icon, Handle<Image>>>,
        Local<Option<Handle<Image>>>,
        Option<ResMut<crate::thumbs::Thumbnails>>,
        Option<Res<crate::echo_tag::EchoIcon>>,
        Local<crate::room_icons::RowImages>,
    ),
    mut texts: ParamSet<(
        Query<(&mut Text, &mut Node), (With<MenuTitle>, Without<MenuRoot>)>,
        Query<(&mut Text, &mut Node), (With<MenuStatus>, Without<MenuRoot>)>,
        Query<(&mut Text, &mut Node), (With<MenuText>, Without<MenuRoot>)>,
        Query<&mut Text, With<MenuHint>>,
        Query<(&mut Text, &mut Node), (With<MenuEmphasis>, Without<MenuRoot>)>,
    )>,
    (windows, ui_cameras, mut panel_fit): (
        Query<&Window, With<bevy::window::PrimaryWindow>>,
        Query<&Camera, With<bevy::ui::IsDefaultUiCamera>>,
        Query<&mut UiTransform, With<MenuPanel>>,
    ),
    mut last_aspect: Local<f32>,
    (touch, mut fit, safe): (
        Option<Res<MenuTouch>>,
        ResMut<MenuFit>,
        Option<Res<crate::safe_area::SafeArea>>,
    ),
    (mut pressed, pointers, mut waiting): (
        ResMut<RowPressed>,
        Query<&PointerPressState>,
        Local<bool>,
    ),
) {
    // Released, or the finger's pointer is gone.
    if pressed.0 && !pointers.iter().any(PointerPressState::is_any_pressed) {
        pressed.0 = false;
    }
    let ui_viewport = ui_cameras
        .single()
        .ok()
        .and_then(Camera::logical_viewport_size)
        .map(|s| (s.x, s.y));
    // The window without the safe area's insets (a phone's notch and home
    // bar): the safe area's UI camera draws the menu there, so its vh are
    // of that height.
    let window = windows.single().ok().map(|w| {
        let size = crate::safe_area::ui_area(w, safe.as_deref()).1;
        (size.x, size.y)
    });
    let viewport_aspect = menu_aspect(ui_viewport, window);
    let height_px = menu_viewport(ui_viewport, window).map_or(720.0, |(_, h)| h);
    // A narrow viewport (a phone in portrait): the layout of the
    // narrowest full-width panel, scaled to the width.
    let (aspect, scale) = menu_fit(viewport_aspect);
    // Touch mode (spec 3.2.2): rows a finger high, lists paged by the
    // room the window has for them.
    let touch = touch.is_some_and(|t| t.0);
    let new_fit = if view.open {
        MenuFit {
            page: page_fit(&view, aspect, scale, height_px, touch),
            room: touch
                .then(|| touch_room(&view, aspect, scale, height_px))
                .flatten(),
        }
    } else {
        MenuFit {
            page: PageFit::default(),
            room: fit.room.filter(|_| touch),
        }
    };
    let refit = *fit != new_fit;
    if refit {
        *fit = new_fit;
    }
    let resized = (viewport_aspect - *last_aspect).abs() > 1e-3 || refit;
    *last_aspect = viewport_aspect;
    for mut n in &mut panel {
        let max = if scale < 1.0 {
            vh(PANEL_MAX_VW * MENU_MIN_ASPECT)
        } else {
            vw(PANEL_MAX_VW)
        };
        // Laid out wider than the viewport: it must not shrink to it.
        let shrink = if scale < 1.0 { 0.0 } else { 1.0 };
        if n.max_width != max || n.flex_shrink != shrink {
            n.max_width = max;
            n.flex_shrink = shrink;
        }
        let max_h = vh(fit.page.budget_vh);
        if n.max_height != max_h {
            n.max_height = max_h;
        }
    }
    let side = view.side && scale >= 1.0;
    let low = view.side && !side;
    // (Scaled about its middle: moved down by the half of what it lost.)
    let down = percent(if low { 50.0 * (1.0 - scale) } else { 0.0 });
    for mut t in &mut panel_fit {
        if t.scale != Vec2::splat(scale) {
            t.scale = Vec2::splat(scale);
        }
        if t.translation.y != down {
            t.translation.y = down;
        }
    }
    // Rows of a new page appear a frame after they were spawned: style them
    // then, too.
    if !view.is_changed() && !resized && !*waiting && !rows.iter().any(|(r, ..)| r.is_added()) {
        return;
    }
    let Ok((mut node, mut veil)) = root.single_mut() else {
        return;
    };
    let display = if view.open {
        Display::Flex
    } else {
        Display::None
    };
    if node.display != display {
        node.display = display;
    }
    // The side panel (the character editor): docked left, the scene
    // beside it free.
    // World → Regions: docked right, the globe left of it.
    let justify = if side || view.list.is_some() {
        JustifyContent::FlexStart
    } else if view.dock_right {
        JustifyContent::FlexEnd
    } else {
        JustifyContent::Center
    };
    let docked = view.side || view.dock_right || view.strip.is_some() || view.list.is_some();
    let veil_colour = Color::srgba(0.0, 0.0, 0.0, if docked { 0.0 } else { 0.45 });
    if veil.0 != veil_colour {
        veil.0 = veil_colour;
    }
    if node.justify_content != justify {
        node.justify_content = justify;
        node.padding = if side || view.list.is_some() {
            UiRect::left(vh(LIST_LEFT_VH))
        } else if view.dock_right {
            UiRect::right(vh(DOCK_MARGIN_VH))
        } else {
            UiRect::ZERO
        };
    }
    let align = if view.strip.is_some() || low {
        AlignItems::FlexEnd
    } else {
        AlignItems::Center
    };
    let bottom = if view.strip.is_some() || low {
        vh(STRIP_MARGIN_VH)
    } else {
        Val::ZERO
    };
    if node.align_items != align || node.padding.bottom != bottom {
        node.align_items = align;
        node.padding.bottom = bottom;
    }
    if !view.open {
        *page = None;
        return;
    }
    let key = (
        view.list.clone(),
        view.title.clone(),
        view.items.clone(),
        view.dimmed.clone(),
        view.grid.clone(),
        view.marks.clone(),
        view.calendar.clone(),
    );
    // The same page's rows wait for a press on them to end (RowPressed).
    *waiting = pressed.0 && page.as_ref().is_some_and(|p| p.1 == key.1 && *p != key);
    if !*waiting && page.as_ref() != Some(&key) {
        if let Ok((list, mut node)) = list.single_mut() {
            // A grid wraps its cells into rows; a list is a column (the
            // calendar's rows of cells too).
            let (dir, wrap, gap) = match (&view.grid, &view.calendar) {
                (_, Some(_)) => (FlexDirection::Column, FlexWrap::NoWrap, Val::ZERO),
                (Some(_), _) => (FlexDirection::Row, FlexWrap::Wrap, vh(GRID_GAP_VH)),
                (None, None) => (FlexDirection::Column, FlexWrap::NoWrap, vh(LIST_GAP_VH)),
            };
            node.flex_direction = dir;
            node.flex_wrap = wrap;
            node.row_gap = gap;
            node.column_gap = match (&view.grid, &view.calendar) {
                (Some(_), None) => Val::Percent(GRID_GAP_PCT),
                _ => Val::ZERO,
            };
            match (&view.grid, &view.calendar) {
                (_, Some(c)) => spawn_calendar(&mut commands, list, &view, c),
                (Some(g), _) => spawn_grid(
                    &mut commands,
                    list,
                    &view,
                    g,
                    &mut icons,
                    &mut images,
                    thumbs.as_deref_mut(),
                ),
                (None, None) if view.list.is_some() => {
                    spawn_list(&mut commands, list, &view, &mut row_images, &mut images);
                }
                (None, None) => {
                    let mark = view.marks.iter().any(|m| m.unicorn).then(|| {
                        unicorn
                            .get_or_insert_with(|| unicorn_mark(&mut images))
                            .clone()
                    });
                    let speaker = speaker.as_deref().map(|i| i.0.clone());
                    spawn_rows(&mut commands, list, &view, mark, speaker)
                }
            }
        }
        if let Ok(mut p) = panel.single_mut() {
            p.width = vh(view_panel_vh(&view, aspect));
            p.padding = UiRect::axes(
                vh(if view.list.is_some() {
                    LIST_PANEL_PAD_VH
                } else {
                    PANEL_PAD_X_VH
                }),
                vh(PANEL_PAD_Y_VH),
            );
        }
        *page = Some(key);
    }
    for (row, mut bg, mut border, marked) in &mut rows {
        if *waiting {
            break;
        }
        let focused = row.0 == view.focused;
        bg.0 = if focused { ROW_FOCUSED } else { ROW };
        *border = BorderColor::all(match (focused, marked.is_some_and(|m| m.0)) {
            (true, _) => FOCUS,
            (false, true) => MARKED,
            _ => Color::NONE,
        });
    }
    set_text_or_hide(&mut texts.p0(), &view.title);
    set_text_or_hide(&mut texts.p1(), &view.status);
    // A page too tall for the window drops description paragraphs.
    let shown = fit.page.paragraphs.min(view.text.len());
    set_text_or_hide(&mut texts.p2(), &view.text[..shown].join("\n"));
    set_text(&mut texts.p3(), &view.hint);
    set_text_or_hide(&mut texts.p4(), &view.emphasis.join("\n"));
}

/// The panel's text sizes and the menu's layer: the start room's list has
/// smaller ones, and its question over a ride's cover lies over it.
#[allow(clippy::type_complexity)] // a Bevy system
fn style_menu(
    view: Res<MenuView>,
    mut fonts: ParamSet<(
        Query<&mut TextFont, With<MenuTitle>>,
        Query<&mut TextFont, With<MenuStatus>>,
        Query<&mut TextFont, With<MenuHint>>,
        Query<&mut TextFont, With<MenuText>>,
    )>,
    mut root: Query<&mut GlobalZIndex, With<MenuRoot>>,
) {
    if !view.is_changed() {
        return;
    }
    let size =
        |normal: f32, list: f32| FontSize::Vh(if view.list.is_some() { list } else { normal });
    let set = |f: Mut<TextFont>, to: FontSize| {
        let mut f = f;
        if f.font_size != to {
            f.font_size = to;
        }
    };
    for f in &mut fonts.p0() {
        set(f, size(TITLE_VH, LIST_TITLE_VH));
    }
    for f in &mut fonts.p1() {
        set(f, size(TEXT_VH, LIST_HINT_VH));
    }
    for f in &mut fonts.p2() {
        set(f, size(HINT_VH, LIST_HINT_VH));
    }
    for f in &mut fonts.p3() {
        set(f, size(TEXT_VH, LIST_HINT_VH));
    }
    let z = GlobalZIndex(if view.over_cover {
        OVER_COVER_Z
    } else {
        MENU_Z
    });
    for mut r in &mut root {
        r.set_if_neq(z);
    }
}

/// The loading strip's bar (spec 3.2.8).
fn draw_strip(
    view: Res<MenuView>,
    mut bar: Query<&mut Node, (With<MenuStripBar>, Without<MenuStripFill>)>,
    mut fill: Query<&mut Node, With<MenuStripFill>>,
) {
    let fraction = view.strip.and_then(|s| s.fraction);
    let display = if fraction.is_some() {
        Display::Flex
    } else {
        Display::None
    };
    for mut n in &mut bar {
        if n.display != display {
            n.display = display;
        }
    }
    let width = percent(fraction.unwrap_or(0.0).clamp(0.0, 1.0) * 100.0);
    for mut n in &mut fill {
        if n.width != width {
            n.width = width;
        }
    }
}

/// The ride map's picture (straight RGBA, [`MAP_PX`]²).
fn map_image(map: &MenuMap, images: &mut Assets<Image>) -> Option<(Handle<Image>, String, f32)> {
    use bevy::asset::RenderAssetUsages;
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
    let img = ocw_map::ride::render_marked_gaps(
        &map.track,
        &map.offroad,
        &map.outside,
        MAP_PX,
        MAP_PX,
        map.imperial,
        ocw_map::style::Shade::Day,
    )?;
    let handle = images.add(Image::new(
        Extent3d {
            width: img.width,
            height: img.height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        img.rgba,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    ));
    Some((handle, img.scale, img.scale_px / MAP_PX as f32))
}

/// The chart's bars and the map beside them (spawned again when either
/// changes).
fn draw_chart(
    mut commands: Commands,
    view: Res<MenuView>,
    mut images: ResMut<Assets<Image>>,
    mut node: Query<(Entity, &mut Node), With<MenuChartNode>>,
    mut last: Local<Option<(Option<MenuChart>, Option<MenuMap>)>>,
) {
    let now = (
        view.chart.clone().filter(|_| view.open),
        view.map.clone().filter(|_| view.open),
    );
    if last.as_ref() == Some(&now) {
        return;
    }
    *last = Some(now.clone());
    let Ok((e, mut n)) = node.single_mut() else {
        return;
    };
    commands.entity(e).despawn_children();
    let (chart, map) = now;
    let picture = map.as_ref().and_then(|m| map_image(m, &mut images));
    if chart.is_none() && picture.is_none() {
        n.display = Display::None;
        return;
    }
    n.display = Display::Flex;
    commands.entity(e).with_children(|c| {
        if let Some(chart) = &chart {
            c.spawn(Node {
                flex_direction: FlexDirection::Column,
                flex_grow: 1.0,
                row_gap: vh(CHART_GAP_VH),
                ..default()
            })
            .with_children(|c| draw_bars(c, chart));
        }
        if let (Some(map), Some((handle, scale, _bar))) = (&map, picture) {
            let side = map_side_vh();
            c.spawn(Node {
                flex_direction: FlexDirection::Column,
                row_gap: vh(CHART_GAP_VH),
                ..default()
            })
            .with_children(|col| {
                if !map.caption.is_empty() {
                    col.spawn((
                        Text::new(map.caption.clone()),
                        font(TEXT_VH),
                        TextColor(DIM),
                    ));
                }
                col.spawn((
                    Node {
                        width: vh(side),
                        height: vh(side),
                        border_radius: BorderRadius::all(vh(0.8)),
                        ..default()
                    },
                    ImageNode::new(handle),
                    MenuMapImage,
                ))
                .with_children(|pic| {
                    // The scale bar's label over its bar (lower left).
                    pic.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: vh(side * (ocw_map::ride::SCALE_INSET_PX / MAP_PX as f32)),
                            bottom: vh(
                                side * (2.0 * ocw_map::ride::SCALE_INSET_PX + 2.0) / MAP_PX as f32
                            ),
                            ..default()
                        },
                        Text::new(scale),
                        TextLayout::no_wrap(),
                        font(MAP_SCALE_VH),
                        TextColor(Color::srgb(0.15, 0.15, 0.17)),
                    ));
                });
            });
        }
    });
}

/// A chart's caption and bars.
fn draw_bars(c: &mut ChildSpawnerCommands, chart: &MenuChart) {
    let width = 100.0 / chart.bars.len().max(1) as f32;
    if !chart.caption.is_empty() {
        c.spawn((
            Text::new(chart.caption.clone()),
            font(TEXT_VH),
            TextColor(DIM),
        ));
    }
    c.spawn(Node {
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::FlexEnd,
        ..default()
    })
    .with_children(|row| {
        for bar in &chart.bars {
            let colour = if bar.best { FOCUS } else { CHART_BAR };
            row.spawn(Node {
                width: Val::Percent(width),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: vh(CHART_GAP_VH),
                ..default()
            })
            .with_children(|col| {
                col.spawn((
                    Text::new(bar.text.clone()),
                    font(CHART_TEXT_VH),
                    TextColor(TEXT),
                ));
                col.spawn(Node {
                    width: Val::Percent(64.0),
                    height: vh(CHART_BAR_VH),
                    flex_direction: FlexDirection::Column,
                    justify_content: JustifyContent::FlexEnd,
                    ..default()
                })
                .with_children(|area| {
                    area.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            height: vh(bar.value.clamp(0.0, 1.0) * CHART_BAR_VH),
                            border_radius: BorderRadius::top(vh(0.5)),
                            ..default()
                        },
                        BackgroundColor(colour),
                        MenuChartBar,
                    ));
                    if let Some(m) = bar.mark {
                        area.spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Percent(-12.0),
                                width: Val::Percent(124.0),
                                bottom: vh(m.clamp(0.0, 1.0) * CHART_BAR_VH),
                                height: vh(0.5),
                                ..default()
                            },
                            BackgroundColor(TEXT),
                        ));
                    }
                });
                col.spawn((
                    Text::new(bar.label.clone()),
                    font(CHART_TEXT_VH),
                    TextColor(DIM),
                ));
            });
        }
    });
}

/// Sets the text; an empty one takes no room (as [`page_height_vh`] counts).
fn set_text_or_hide(
    q: &mut Query<(&mut Text, &mut Node), impl bevy::ecs::query::QueryFilter>,
    s: &str,
) {
    for (mut t, mut node) in q.iter_mut() {
        if t.0 != s {
            s.clone_into(&mut t.0);
        }
        let display = if s.is_empty() {
            Display::None
        } else {
            Display::Flex
        };
        if node.display != display {
            node.display = display;
        }
    }
}

fn set_text(q: &mut Query<&mut Text, impl bevy::ecs::query::QueryFilter>, s: &str) {
    for mut t in q.iter_mut() {
        if t.0 != s {
            s.clone_into(&mut t.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_wraps_at_words_like_the_monospaced_font() {
        // 10 columns at 2 vh (1.2 vh per glyph) in 12 vh.
        assert_eq!(wrapped_lines("", 12.0, 2.0), 1);
        assert_eq!(wrapped_lines("0123456789", 12.0, 2.0), 1);
        assert_eq!(wrapped_lines("aaaa bbbbb", 12.0, 2.0), 1);
        assert_eq!(wrapped_lines("aaaa bbbbbb", 12.0, 2.0), 2);
        assert_eq!(wrapped_lines("a\nb", 12.0, 2.0), 2);
        // A word longer than a line is broken.
        assert_eq!(wrapped_lines("0123456789012345678901", 12.0, 2.0), 3);
    }

    fn page(text: &[&str], items: usize) -> MenuView {
        MenuView {
            open: true,
            title: "Ride".into(),
            status: String::new(),
            text: text.iter().map(|s| s.to_string()).collect(),
            items: (0..items).map(|i| format!("Item {i}")).collect(),
            focused: 0,
            hint: "Up/Down move   Enter/A select   Esc/B back".into(),
            ..Default::default()
        }
    }

    /// A month calendar as World → Time → Calendar shows it (spec §14
    /// Phase 9 S9a): 42 days, seven buttons, the time, Back.
    fn calendar_view() -> MenuView {
        let days: Vec<CalendarDay> = (0..CALENDAR_DAYS)
            .map(|i| CalendarDay {
                label: format!("{}", i % 31 + 1),
                band: Some([0.9, 0.5, 0.1]),
                moon: (i % 7 == 3).then(|| "●".to_string()),
                outside: i < 3,
                today: i == 20,
                selected: i == 21,
            })
            .collect();
        let controls: Vec<String> = [
            "« 2025",
            "‹ Oct",
            "Today",
            "Dates",
            "Season",
            "Dec ›",
            "2027 »",
            "Time:  < 14:20 >",
            "Select Tue 17 Nov 2026",
            "Back",
        ]
        .map(str::to_owned)
        .to_vec();
        let mut v = page(&[], 0);
        v.title = "November 2026".into();
        v.status = "Mon 16 Nov 2026: sunrise 07:33 · sunset 16:47 · day 9 h 14 min · beech bare · snow line 1,350 m · full moon".into();
        v.items = days
            .iter()
            .map(|d| d.label.clone())
            .chain(controls.clone())
            .collect();
        v.hint = "←→ day  ↑↓ week  PgUp/PgDn, LB/RB month  Enter/A set  Esc/B back".into();
        v.calendar = Some(MenuCalendar {
            title: v.title.clone(),
            weekdays: ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
                .map(str::to_owned)
                .to_vec(),
            days,
            controls,
            legend: ["fresh green", "summer", "autumn colours", "bare", "snow"]
                .map(|n| (n.to_owned(), [0.5, 0.5, 0.5]))
                .to_vec(),
            moon_legend: "● full  ○ new  ◑ ◐ quarters".into(),
        });
        v
    }

    /// The menu lays out in the UI camera's viewport (the studio's 3D
    /// view), else in the window.
    #[test]
    fn the_menu_fits_the_ui_cameras_viewport() {
        let a = menu_aspect(Some((1300.0, 1400.0)), Some((2560.0, 1440.0)));
        assert!((a - 1300.0 / 1400.0).abs() < 1e-6);
        let a = menu_aspect(None, Some((1600.0, 1200.0)));
        assert!((a - 4.0 / 3.0).abs() < 1e-6);
        let a = menu_aspect(Some((0.0, 0.0)), Some((1600.0, 1200.0)));
        assert!((a - 4.0 / 3.0).abs() < 1e-6);
        assert!((menu_aspect(None, None) - 16.0 / 9.0).abs() < 1e-6);
    }

    /// A phone in portrait (regression: at 430 × 839 the title took three
    /// lines of a squeezed panel and *Settings* and *Captures* lay below
    /// the screen, out of a finger's reach): narrower than the panel's
    /// full width the menu keeps that layout and is scaled to the width,
    /// so every page that fits a desktop window fits the phone.
    #[test]
    fn a_narrow_viewport_gets_the_full_layout_scaled_to_its_width() {
        // Wide enough: as it was.
        for a in [16.0 / 9.0, 4.0 / 3.0, MENU_MIN_ASPECT] {
            assert_eq!(menu_fit(a), (a, 1.0));
        }
        for (w, h) in [(430.0, 839.0), (360.0, 640.0), (820.0, 1136.0)] {
            let (aspect, scale) = menu_fit(w / h);
            assert_eq!(aspect, MENU_MIN_ASPECT);
            assert!(scale < 1.0 && scale > 0.3, "{w}x{h}: {scale}");
            // The panel at its full width, scaled, is 94 % of the width …
            let panel_px = PANEL_WIDTH_VH / 100.0 * h * scale;
            assert!((panel_px - 0.94 * w).abs() < 0.5, "{w}x{h}: {panel_px}");
            // … and a page that fills the height's 94 % stays on screen.
            assert!(PANEL_MAX_VH / 100.0 * h * scale < h);
            // The layout is the wide one: the content as wide as at 16:9.
            assert_eq!(content_width_vh(aspect), content_width_vh(16.0 / 9.0));
        }
        assert_eq!(menu_fit(0.0), (0.0, 1.0));
    }

    /// The calendar fits the ten-foot panel at 16:9 and 4:3 with its
    /// status line, its texts have glyphs; the swipe rule.
    #[test]
    fn the_calendar_fits_the_panel() {
        let v = calendar_view();
        for aspect in [16.0 / 9.0, 4.0 / 3.0] {
            let h = page_height_vh(&v, aspect, 0);
            assert!(h <= PANEL_MAX_VH, "{aspect}: {h}");
            assert!(h > 50.0, "{h}");
        }
        let c = v.calendar.as_ref().unwrap();
        for s in c
            .controls
            .iter()
            .chain([&c.moon_legend, &v.hint, &v.status])
        {
            assert!(crate::font::covers(s), "{s}: {:?}", crate::font::missing(s));
        }
        assert_eq!(
            swipe_dir(-200.0, 20.0, 1280.0),
            Some(1),
            "to the left: next"
        );
        assert_eq!(swipe_dir(200.0, -30.0, 1280.0), Some(-1));
        assert_eq!(swipe_dir(40.0, 0.0, 1280.0), None, "a tap");
        assert_eq!(swipe_dir(200.0, 150.0, 1280.0), None, "mostly down");
    }

    /// Drawn headless: every item a pointer target (42 days, seven
    /// buttons, the time, Select, Back), a band per day, the moon glyphs;
    /// Select framed as the page's main button.
    #[test]
    fn the_calendar_draws_headless() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            MenuPlugin,
        ));
        app.init_asset::<Image>();
        app.update();
        *app.world_mut().resource_mut::<MenuView>() = calendar_view();
        app.update();
        app.update();
        let rows = app
            .world_mut()
            .query::<&MenuRow>()
            .iter(app.world())
            .map(|r| r.0)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(rows.len(), CALENDAR_DAYS + CALENDAR_BUTTONS + 3);
        assert_eq!(
            rows.iter().max(),
            Some(&(CALENDAR_DAYS + CALENDAR_BUTTONS + 2))
        );
        let select = CALENDAR_DAYS + CALENDAR_BUTTONS + CALENDAR_SELECT;
        let framed = app
            .world_mut()
            .query::<(&MenuRow, &Marked)>()
            .iter(app.world())
            .filter(|(r, m)| m.0 && r.0 >= CALENDAR_DAYS)
            .map(|(r, _)| r.0)
            .collect::<Vec<_>>();
        assert_eq!(framed, [select]);
        let bands = app
            .world_mut()
            .query::<&CalendarBand>()
            .iter(app.world())
            .count();
        assert_eq!(bands, CALENDAR_DAYS);
        let moons = app
            .world_mut()
            .query::<(&CalendarMoon, &Text)>()
            .iter(app.world())
            .filter(|(_, t)| t.0 == "●")
            .count();
        assert_eq!(moons, 6);
        let texts = app
            .world_mut()
            .query::<&Text>()
            .iter(app.world())
            .map(|t| t.0.clone())
            .collect::<Vec<_>>();
        assert!(texts.iter().any(|t| t == "Today"));
        assert!(texts.iter().any(|t| t == "Select Tue 17 Nov 2026"));
        assert!(texts.iter().any(|t| t == "<") && texts.iter().any(|t| t == ">"));
    }

    /// "Black Forest: choosing to ride from there does nothing" (2026-12-21):
    /// the picked road's name arrived between press and release, the rows
    /// were drawn anew and the click was lost. They stay while pressed, and
    /// the click finds its row in the list as it is then.
    #[test]
    fn a_label_that_changes_while_a_row_is_pressed_keeps_the_click() {
        use bevy::camera::NormalizedRenderTarget;
        use bevy::picking::backend::HitData;
        use bevy::picking::events::Pointer;
        use bevy::picking::pointer::{Location, PointerId};

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            MenuPlugin,
        ));
        app.init_asset::<Image>();
        app.update();
        let show = |app: &mut App, items: &[&str]| {
            let mut v = app.world_mut().resource_mut::<MenuView>();
            v.open = true;
            v.title = "Where to ride".into();
            v.items = items.iter().map(|s| s.to_string()).collect();
            app.update();
            app.update();
        };
        let row = |app: &mut App, i: usize| {
            app.world_mut()
                .query::<(Entity, &MenuRow)>()
                .iter(app.world())
                .find(|(_, r)| r.0 == i)
                .unwrap()
                .0
        };
        show(
            &mut app,
            &[
                "Start point:  48.7606 N, 8.2415 E",
                "Ride from here:  Black Forest",
            ],
        );
        let ride = row(&mut app, 1);
        // A real `Window`: a pointer event climbs to its window and ends
        // there only by that component (an empty entity: it never ends).
        let window = app.world_mut().spawn(Window::default()).id();
        let pointer = Pointer::new(
            PointerId::Mouse,
            Location {
                target: NormalizedRenderTarget::Window(
                    bevy::window::WindowRef::Entity(window)
                        .normalize(None)
                        .unwrap(),
                ),
                position: Vec2::ZERO,
            },
        );
        let hit = HitData::new(window, 0.0, None, None);
        // Press.
        let mut state = PointerPressState::default();
        // (Its fields are private; bevy_picking sets them from the input.)
        *bevy::reflect::GetPath::path_mut::<bool>(&mut state, "primary").unwrap() = true;
        let finger = app.world_mut().spawn(state).id();
        app.world_mut().trigger(PointerPress {
            entity: ride,
            pointer: pointer.clone(),
            button: PointerButton::Primary,
            hit: hit.clone(),
            count: 1,
        });
        // The road's name comes, and a row above.
        show(
            &mut app,
            &[
                "Tour:  on",
                "Start point:  Rettigstraße, 43 m off",
                "Ride from here:  Black Forest",
            ],
        );
        assert!(app.world().get_entity(ride).is_ok(), "the row stayed");
        // Release: the click meets the row it was pressed on.
        app.world_mut().despawn(finger);
        app.world_mut().trigger(PointerClick {
            entity: ride,
            pointer,
            button: PointerButton::Primary,
            hit,
            duration: std::time::Duration::from_millis(60),
            count: 1,
        });
        assert_eq!(
            app.world().resource::<MenuPointer>().0,
            [MenuPointerEvent::Click(2)]
        );
        app.update();
        app.update();
        assert!(app.world().get_entity(ride).is_err(), "drawn anew after");
        assert_ne!(row(&mut app, 2), ride);
    }

    /// A tap shorter than a frame meets the row (or arrow) under it.
    #[test]
    fn a_tap_within_one_frame_meets_the_row_under_it() {
        let boxes = MenuBoxes {
            rows: vec![
                Some([500.0, 200.0, 700.0, 50.0]),
                None,
                Some([500.0, 260.0, 700.0, 50.0]),
            ],
            arrows: vec![(2, 1, [1150.0, 260.0, 40.0, 50.0])],
            // The board on the wall, and on it a row of the list beside a
            // card: the upper one counts.
            beside: vec![
                (MenuPointerEvent::Click(5), [0.0, 0.0, 400.0, 400.0]),
                (MenuPointerEvent::Beside(1), [50.0, 50.0, 100.0, 50.0]),
            ],
            panels: vec![[40.0, 40.0, 200.0, 200.0]],
            scope: None,
        };
        assert_eq!(
            tap_at(&boxes, Vec2::new(10.0, 10.0)),
            Some(MenuPointerEvent::Click(5))
        );
        assert_eq!(
            tap_at(&boxes, Vec2::new(60.0, 150.0)),
            None,
            "the board under a panel"
        );
        assert_eq!(
            tap_at(&boxes, Vec2::new(60.0, 60.0)),
            Some(MenuPointerEvent::Beside(1))
        );
        assert_eq!(
            tap_at(&boxes, Vec2::new(800.0, 280.0)),
            Some(MenuPointerEvent::Click(2))
        );
        assert_eq!(
            tap_at(&boxes, Vec2::new(1160.0, 280.0)),
            Some(MenuPointerEvent::Step(2, 1))
        );
        assert_eq!(
            tap_at(&boxes, Vec2::new(800.0, 255.0)),
            None,
            "between rows"
        );
        assert_eq!(
            tap_at(&boxes, Vec2::new(800.0, 210.0)),
            Some(MenuPointerEvent::Click(0))
        );
    }

    #[test]
    fn a_pressed_row_is_found_by_its_name() {
        let items = ["Start point:  A", "Ride from here:  B", "Back"].map(String::from);
        assert_eq!(row_now("Start point:  x", 0, &items), Some(0));
        assert_eq!(row_now("Ride from here:  B", 0, &items), Some(1));
        assert_eq!(row_now("Search places:  -", 1, &items), None, "gone");
        assert_eq!(row_now("Back", 1, &items), Some(2));
    }

    #[test]
    fn value_rows_split_into_name_and_value() {
        assert_eq!(
            split_value("Clouds:  < 60 % >"),
            Some(("Clouds:  ", "60 %"))
        );
        assert_eq!(split_value("Mode:  fixed"), None);
        assert_eq!(split_value("Back"), None);
    }

    /// A grid of renderings (the character editor's tiles, spec §14 Phase
    /// 4, 4N): every tile gets the picture's room; up to two rows show the
    /// names under the pictures, a larger grid only the pictures (the
    /// status line names the focused one); Back is a name.
    #[test]
    fn rendered_tiles_get_their_pictures_and_names_when_they_fit() {
        use crate::thumbs::{RiderShot, RiderThumb, ThumbKey};
        let tile = |i: u8| GridCell {
            label: format!("Style {i}"),
            thumb: Some(ThumbKey::Rider(RiderThumb {
                look: ocw_core::RiderLook::default(),
                kit: Vec::new(),
                shot: RiderShot::Face,
            })),
            ..Default::default()
        };
        let back = GridCell {
            label: "Back".into(),
            ..Default::default()
        };
        let small = MenuGrid {
            columns: 5,
            cells: (0..7).map(tile).chain([back.clone()]).collect(),
        };
        let large = MenuGrid {
            columns: 5,
            cells: (0..21).map(tile).chain([back.clone()]).collect(),
        };
        assert!(grid_thumbs(&small) && grid_labels(&small));
        assert!(grid_thumbs(&large) && !grid_labels(&large));
        assert_eq!(cell_parts(&small, &small.cells[0]), (true, true));
        assert_eq!(cell_parts(&large, &large.cells[0]), (true, false));
        assert_eq!(cell_parts(&large, &back), (false, true));
        // The heights: a picture row each, the names only on the small one.
        let w = 60.0;
        let row = GRID_ICON_VH + 2.0 * (GRID_PAD_VH + ROW_BORDER_VH);
        let h = grid_height_vh(&large, w);
        assert!((h - (5.0 * row + 4.0 * GRID_GAP_VH)).abs() < 1e-3, "{h}");
        assert!(grid_height_vh(&small, w) > 2.0 * row);
        // A weather grid keeps its labels.
        assert!(grid_labels(&MenuGrid::default()));
    }

    /// A grid page (the weather presets): its height counts the rows of
    /// cells, and 18 presets and Back fit a 16:9 and a 4:3 window.
    #[test]
    fn a_grid_of_nineteen_cells_fits() {
        let cells: Vec<GridCell> = ocw_weather::presets::PRESETS
            .iter()
            .map(|p| GridCell {
                label: ocw_weather::presets::title(p.0),
                icon: ocw_weather::presets::preset(p.0).map(|w| ocw_weather::icon::Icon::of(&w)),
                swatch: None,
                marked: false,
                ..Default::default()
            })
            .chain([GridCell {
                label: "Back".into(),
                ..Default::default()
            }])
            .collect();
        let mut v = page(&["Choose a weather."], cells.len());
        v.status = "Thunderstorm: cloudburst, gusts, lightning - Enter: in 1 min".into();
        v.grid = Some(MenuGrid { columns: 5, cells });
        // All of it at 16:9; at 4:3 the description may give way.
        assert!(page_height_vh(&v, 16.0 / 9.0, 1) <= PANEL_MAX_VH);
        for aspect in [16.0 / 9.0, 4.0 / 3.0] {
            let h = page_height_vh(&v, aspect, fitted_paragraphs(&v, aspect));
            assert!(h <= PANEL_MAX_VH, "{aspect}: {h}");
            assert!(h > 4.0 * GRID_ICON_VH, "{h}");
        }
        // At 16:9 every label fits on one line of its cell.
        let w = view_content_vh(&v, 16.0 / 9.0);
        let cell = grid_cell_vh(5, w) - 2.0 * (GRID_PAD_VH + ROW_BORDER_VH);
        for c in &v.grid.as_ref().unwrap().cells {
            assert_eq!(
                wrapped_lines(&c.label, cell, GRID_LABEL_VH),
                1,
                "{}",
                c.label
            );
        }
    }

    #[test]
    fn the_page_height_adds_up_the_parts() {
        let empty = page(&[], 0);
        let one = page(&[], 1);
        let row = ITEM_VH * LINE_HEIGHT + 2.0 * (ROW_PAD_Y_VH + ROW_BORDER_VH);
        let h = |v: &MenuView| page_height_vh(v, 16.0 / 9.0, v.text.len());
        assert!((h(&one) - h(&empty) - row).abs() < 1e-4);
        let two = page(&[], 2);
        assert!((h(&two) - h(&one) - row - LIST_GAP_VH).abs() < 1e-4);
        // A text line and its gap; a status line likewise.
        let text = page(&["Short."], 2);
        assert!((h(&text) - h(&two) - TEXT_VH * LINE_HEIGHT - PANEL_GAP_VH).abs() < 1e-4);
        // A narrower window wraps more.
        let words = "word ".repeat(40);
        let long = page(&[words.trim_end()], 2);
        assert!(page_height_vh(&long, 1.0, 1) > page_height_vh(&long, 16.0 / 9.0, 1));
        assert!(content_width_vh(1.0) < content_width_vh(16.0 / 9.0));
    }

    /// Regression: the Ride page (seven items and two paragraphs) ran off
    /// the bottom of a 1280x720 window, "Back" was cut off. A page too
    /// tall drops description paragraphs from the end, never items.
    #[test]
    fn a_page_too_tall_drops_its_text_not_its_items() {
        let para = "Local events on this route: everyone lines up at the start, 3-2-1-GO. Races and time trials end at the finish with a results table.";
        let v = page(&[para, para, para], 7);
        for aspect in [16.0 / 9.0, 4.0 / 3.0, 1.0] {
            let k = fitted_paragraphs(&v, aspect);
            assert!(k < 3, "{aspect}: {k}");
            assert!(page_height_vh(&v, aspect, k) <= PANEL_MAX_VH, "{aspect}");
        }
        // Short pages keep everything.
        let v = page(&[para], 3);
        assert_eq!(fitted_paragraphs(&v, 16.0 / 9.0), 1);
    }

    /// A row's height on the screen (logical px) as laid out by `fit`.
    fn row_px(v: &MenuView, aspect: f32, fit: &PageFit, scale: f32, h: f32) -> f32 {
        let w = view_content_vh(v, aspect) - 2.0 * (ROW_PAD_X_VH + ROW_BORDER_VH);
        let natural = v
            .items
            .iter()
            .map(|l| {
                wrapped_lines(l, w, ITEM_VH) as f32 * ITEM_VH * LINE_HEIGHT
                    + 2.0 * (ROW_PAD_Y_VH + ROW_BORDER_VH)
            })
            .fold(f32::MAX, f32::min);
        natural.max(fit.row_vh) * scale * h / 100.0
    }

    /// The start room's list (spec 3.2.8): from 4:3 to ultrawide its seven
    /// rows, its title, name and hint fit the window, and every line of a
    /// row its panel; by touch every row is a finger high.
    #[test]
    fn the_start_rooms_list_fits_from_4_3_to_ultrawide() {
        let labels = [
            "Connect your trainer",
            "Ride again",
            "Where to ride",
            "Open rooms",
            "Planned rides",
            "Workshop",
            "More",
        ];
        let second = "x".repeat(LIST_SECOND_CHARS);
        let v = MenuView {
            open: true,
            title: "Open Cycling World".into(),
            status: "Ada Rider".into(),
            items: labels.map(str::to_owned).to_vec(),
            hint: "Enter/A open   Esc/B more, quit".into(),
            list: Some(
                labels
                    .iter()
                    .map(|l| ListRow {
                        icon: Some(RowIcon::More),
                        second: match *l {
                            "Ride again" => format!("{second}\n{second}"),
                            _ => second.clone(),
                        },
                        ..Default::default()
                    })
                    .collect(),
            ),
            ..Default::default()
        };
        let inner = ROOM_LIST_WIDTH_VH - 2.0 * (LIST_PANEL_PAD_VH + PANEL_BORDER_VH);
        let row =
            inner - 2.0 * (LIST_ROW_PAD_VH.0 + ROW_BORDER_VH) - LIST_ICON_VH - LIST_ICON_GAP_VH;
        let wide = |s: &str, font: f32| s.chars().count() as f32 * ADVANCE_EM * font;
        assert!(wide(&v.title, LIST_TITLE_VH) <= inner);
        assert!(wide(&v.hint, LIST_HINT_VH) <= inner);
        for l in labels {
            // The headings' font is narrower: under half an em a letter.
            let wide = l.chars().count() as f32 * 0.5 * LIST_LABEL_VH;
            assert!(wide <= row, "{l}");
        }
        assert!(wide(&second, LIST_SECOND_VH) <= row);
        for (w, h) in [
            (1024.0, 768.0),
            (1280.0, 800.0),
            (1280.0, 720.0),
            (1920.0, 1080.0),
            (2560.0, 1080.0),
            (3840.0, 1080.0),
        ] {
            let (aspect, scale) = menu_fit(w / h);
            assert_eq!(scale, 1.0, "{w}x{h}");
            for touch in [false, true] {
                let fit = page_fit(&v, aspect, scale, h, touch);
                let high = page_height_rows_vh(&v, aspect, fit.paragraphs, fit.row_vh);
                assert!(high <= PANEL_MAX_VH, "{w}x{h}: {high} vh");
                if touch {
                    assert_eq!(touch_room(&v, aspect, scale, h), None, "{w}x{h}");
                    let px = list_row_vh().max(fit.row_vh) * h / 100.0;
                    assert!(px >= TOUCH_TARGET_PX - 0.01, "{w}x{h}: {px} px");
                }
            }
        }
    }

    /// Touch mode (spec 3.2.2): every row of a list at least a finger's
    /// 48 px high on a phone in portrait and turned, a tablet and a small
    /// window – the page with as many items as the measured room still
    /// fits its panel, with one more it would not; a description drops
    /// its paragraphs first. Without touch mode nothing changes.
    #[test]
    fn touch_mode_rows_are_a_finger_high_and_the_room_fits() {
        let para =
            "Touch: sides steer, top faster, bottom slower. Touch mode: menu rows a finger high.";
        // Viewports (logical px): phone portrait and landscape (the
        // safe area's height), a tablet both ways, a small and a 720p
        // desktop window.
        let cases = [
            (430.0, 839.0, None),
            (932.0, 409.0, Some(5)),
            (820.0, 1180.0, None),
            (1180.0, 820.0, None),
            (800.0, 450.0, Some(6)),
            (1280.0, 720.0, None),
        ];
        for (w, h, want_room) in cases {
            let (aspect, scale) = menu_fit(w / h);
            let base = page(&[para, para], 0);
            let room = touch_room(&base, aspect, scale, h);
            assert_eq!(room, want_room, "{w}x{h}");
            let n = room.unwrap_or(MENU_MAX_ITEMS);
            let mut v = page(&[para, para], n);
            v.items[n - 1] = "Back".into();
            let fit = page_fit(&v, aspect, scale, h, true);
            let px = row_px(&v, aspect, &fit, scale, h);
            assert!(px >= TOUCH_TARGET_PX - 0.01, "{w}x{h}: {px:.1} px");
            assert!(
                page_height_rows_vh(&v, aspect, fit.paragraphs, fit.row_vh) <= fit.budget_vh,
                "{w}x{h}"
            );
            // The panel stays on the screen.
            assert!(fit.budget_vh * scale <= 94.01, "{w}x{h}: {}", fit.budget_vh);
            if room.is_some() {
                // One more item would not fit at a finger's height.
                let mut more = page(&[], n + 1);
                more.title = base.title.clone();
                let t = touch_row_vh(h, scale);
                assert!(
                    page_height_rows_vh(&more, aspect, 0, t) > fit.budget_vh,
                    "{w}x{h}"
                );
            }
            // Without touch mode: as before.
            let plain = page_fit(&v, aspect, scale, h, false);
            assert_eq!(plain.paragraphs, fitted_paragraphs(&v, aspect));
            assert_eq!((plain.row_vh, plain.budget_vh), (0.0, PANEL_MAX_VH));
        }
        // A phone in portrait: the scaled menu takes the free height, so
        // all seven items and the description fit at a finger's height.
        let (aspect, scale) = menu_fit(430.0 / 839.0);
        let v = page(&[para, para], MENU_MAX_ITEMS);
        let fit = page_fit(&v, aspect, scale, 839.0, true);
        assert_eq!(fit.paragraphs, 2);
        assert!(row_px(&v, aspect, &fit, scale, 839.0) >= 47.99);
        // A page with more items than the room (the model pages by the
        // room; this is the fallback when even its pages do not fit) keeps
        // them all: the rows as high as fit, never lower than their text.
        let (aspect, scale) = menu_fit(932.0 / 409.0);
        let v = page(&[para], MENU_MAX_ITEMS);
        let fit = page_fit(&v, aspect, scale, 409.0, true);
        assert_eq!(fit.paragraphs, 0);
        assert!(fit.row_vh > 0.0 && fit.row_vh < touch_row_vh(409.0, scale));
        assert!(page_height_rows_vh(&v, aspect, 0, fit.row_vh) <= fit.budget_vh);
        assert!(row_px(&v, aspect, &fit, scale, 409.0) > 40.0);
        // Grids keep their cells (larger than a finger already).
        let mut g = page(&[], 3);
        g.grid = Some(MenuGrid {
            columns: 3,
            cells: vec![GridCell::default(); 3],
        });
        assert_eq!(page_fit(&g, aspect, scale, 409.0, true).row_vh, 0.0);
    }

    /// Headless: in touch mode the drawn rows get the finger's height as
    /// their least height and the room is measured; off again, the rows
    /// are as high as their text.
    #[test]
    fn touch_mode_sizes_the_drawn_rows() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            MenuPlugin,
        ));
        app.init_asset::<Image>();
        app.update();
        *app.world_mut().resource_mut::<MenuView>() = MenuView {
            open: true,
            title: "Touch and unicorn mode".into(),
            items: vec!["Touch mode:  < auto >".into(), "Back".into()],
            dimmed: vec![false, false],
            ..Default::default()
        };
        let min_heights = |app: &mut App| {
            app.world_mut()
                .query_filtered::<&Node, With<MenuRow>>()
                .iter(app.world())
                .map(|n| n.min_height)
                .collect::<Vec<_>>()
        };
        app.update();
        app.update();
        assert_eq!(min_heights(&mut app), vec![Val::Auto; 2]);
        app.insert_resource(MenuTouch(true));
        app.update();
        app.update();
        // No window: 720 px high, so 48 px are 6.67 vh.
        let fit = *app.world().resource::<MenuFit>();
        assert!((fit.page.row_vh - 4800.0 / 720.0).abs() < 1e-3, "{fit:?}");
        assert_eq!(fit.room, None);
        assert_eq!(min_heights(&mut app), vec![vh(fit.page.row_vh); 2]);
        let stretched = app
            .world_mut()
            .query_filtered::<&Node, With<MenuArrow>>()
            .iter(app.world())
            .all(|n| n.align_self == AlignSelf::Stretch);
        assert!(stretched);
        app.insert_resource(MenuTouch(false));
        app.update();
        app.update();
        assert_eq!(min_heights(&mut app), vec![Val::Auto; 2]);
    }

    /// The training history's power curve (spec §14 Phase 7): its height
    /// is counted, and its bars are drawn.
    #[test]
    fn a_chart_is_counted_and_drawn() {
        let chart = MenuChart {
            caption: "Power curve".into(),
            bars: (0..10)
                .map(|i| ChartBar {
                    label: format!("{i}m"),
                    value: 1.0 - i as f32 * 0.08,
                    text: format!("{}", 800 - i * 50),
                    mark: Some(0.9),
                    best: i == 3,
                })
                .collect(),
        };
        let mut v = page(&["Short."], 3);
        let without = page_height_vh(&v, 16.0 / 9.0, 1);
        v.chart = Some(chart.clone());
        let with = page_height_vh(&v, 16.0 / 9.0, 1);
        assert!((with - without - chart_height_vh(&chart) - PANEL_GAP_VH).abs() < 1e-4);
        assert!(with <= PANEL_MAX_VH);
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            MenuPlugin,
        ));
        app.init_asset::<Image>();
        app.update();
        *app.world_mut().resource_mut::<MenuView>() = MenuView { open: true, ..v };
        app.update();
        app.update();
        let bars = app
            .world_mut()
            .query::<&MenuChartBar>()
            .iter(app.world())
            .count();
        assert_eq!(bars, 10);
        app.world_mut().resource_mut::<MenuView>().chart = None;
        app.update();
        app.update();
        let bars = app
            .world_mut()
            .query::<&MenuChartBar>()
            .iter(app.world())
            .count();
        assert_eq!(bars, 0);
    }

    /// The loading strip (spec 3.2.8): at the lower edge, no veil, no empty
    /// title line, its bar as far as the load; the next page is a page
    /// again.
    #[test]
    fn the_loading_strip_lies_at_the_lower_edge_with_its_bar() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            MenuPlugin,
        ));
        app.init_asset::<Image>();
        app.update();
        let strip = |fraction| MenuView {
            open: true,
            status: "Vaduz – Malbun: loading roads, 62 %".into(),
            items: vec!["Cancel".into()],
            strip: Some(MenuStrip { fraction }),
            wide: true,
            ..default()
        };
        let mut look = |v: MenuView| {
            *app.world_mut().resource_mut::<MenuView>() = v;
            app.update();
            app.update();
            let w = app.world_mut();
            let (root, veil) = w
                .query_filtered::<(&Node, &BackgroundColor), With<MenuRoot>>()
                .single(w)
                .map(|(n, b)| (n.clone(), b.0.alpha()))
                .unwrap();
            let title = w
                .query_filtered::<&Node, With<MenuTitle>>()
                .single(w)
                .unwrap()
                .display;
            let bar = w
                .query_filtered::<&Node, With<MenuStripBar>>()
                .single(w)
                .unwrap()
                .display;
            let fill = w
                .query_filtered::<&Node, With<MenuStripFill>>()
                .single(w)
                .unwrap()
                .width;
            (
                root.align_items,
                root.padding.bottom,
                veil,
                title,
                bar,
                fill,
            )
        };
        let v = strip(Some(0.62));
        // About a quarter of the window at most: the room stays visible.
        assert!(page_height_vh(&v, 16.0 / 9.0, 0) < 28.0);
        let (align, bottom, veil, title, bar, fill) = look(v);
        assert_eq!((align, bottom), (AlignItems::FlexEnd, vh(STRIP_MARGIN_VH)));
        assert_eq!((veil, title, bar), (0.0, Display::None, Display::Flex));
        assert_eq!(fill, percent(62.0));
        // Not known how far: no bar (no invented number).
        assert_eq!(look(strip(None)).4, Display::None);
        let (align, bottom, veil, title, bar, _) = look(page(&["Short."], 3));
        assert_eq!((align, bottom), (AlignItems::Center, Val::ZERO));
        assert!(veil > 0.4);
        assert_eq!((title, bar), (Display::Flex, Display::None));
    }

    /// The panel beside the rider (*Name, height, weight*): at the left of
    /// a wide window; on an upright phone, where it ran out of the screen,
    /// as wide as the window and at its lower edge.
    #[test]
    fn the_side_panel_stays_in_an_upright_window() {
        for (w, h, wide) in [
            (1280, 720, true),
            (844, 390, true),
            (390, 844, false),
            (360, 640, false),
        ] {
            let mut app = App::new();
            app.add_plugins((
                MinimalPlugins,
                bevy::asset::AssetPlugin::default(),
                MenuPlugin,
            ));
            app.init_asset::<Image>();
            app.world_mut().spawn((
                Window {
                    resolution: bevy::window::WindowResolution::new(w, h),
                    ..default()
                },
                bevy::window::PrimaryWindow,
            ));
            app.update();
            *app.world_mut().resource_mut::<MenuView>() = MenuView {
                side: true,
                ..page(&["Short."], 4)
            };
            app.update();
            app.update();
            let world = app.world_mut();
            let root = (world.query_filtered::<&Node, With<MenuRoot>>())
                .single(world)
                .unwrap()
                .clone();
            let (panel, fit) = (world.query_filtered::<(&Node, &UiTransform), With<MenuPanel>>())
                .single(world)
                .unwrap();
            let (aspect, scale) = menu_fit(w as f32 / h as f32);
            assert_eq!(fit.scale, Vec2::splat(scale), "{w}x{h}");
            if wide {
                assert_eq!(root.justify_content, JustifyContent::FlexStart);
                assert_eq!(root.align_items, AlignItems::Center);
                assert_eq!(panel.width, vh(SIDE_PANEL_WIDTH_VH));
                assert_eq!(fit.translation.y, percent(0.0));
                continue;
            }
            assert_eq!(aspect, MENU_MIN_ASPECT);
            // In the middle and scaled about it: 94 % of the window's width.
            assert_eq!(root.justify_content, JustifyContent::Center);
            assert_eq!(root.padding.left, Val::ZERO);
            assert_eq!(panel.width, vh(PANEL_WIDTH_VH));
            assert_eq!(root.align_items, AlignItems::FlexEnd);
            assert_eq!(fit.translation.y, percent(50.0 * (1.0 - scale)));
        }
    }

    /// A ride's map (spec 14 Phase 7, 7A): beside the chart it takes no
    /// more height; alone it takes the chart's; its picture is drawn and
    /// goes with the map.
    #[test]
    fn a_map_is_counted_and_drawn_beside_the_chart() {
        let chart = MenuChart {
            caption: "Power curve".into(),
            bars: (0..8)
                .map(|i| ChartBar {
                    label: format!("{i}m"),
                    value: 0.5,
                    text: "300".into(),
                    mark: None,
                    best: false,
                })
                .collect(),
        };
        let map = MenuMap {
            caption: "Track (north up)".into(),
            track: (0..40)
                .map(|i| {
                    let a = i as f64 / 40.0 * std::f64::consts::TAU;
                    [47.1 + 0.004 * a.sin(), 9.5 + 0.006 * a.cos()]
                })
                .collect(),
            imperial: false,
            offroad: Vec::new(),
            outside: Vec::new(),
        };
        let mut v = page(&["Short."], 6);
        v.chart = Some(chart.clone());
        let with_chart = page_height_vh(&v, 16.0 / 9.0, 1);
        v.map = Some(map.clone());
        assert!((page_height_vh(&v, 16.0 / 9.0, 1) - with_chart).abs() < 1e-4);
        assert!((map_height_vh(&map) - chart_height_vh(&chart)).abs() < 1e-4);
        v.chart = None;
        assert!((page_height_vh(&v, 16.0 / 9.0, 1) - with_chart).abs() < 1e-4);
        assert!(with_chart <= PANEL_MAX_VH);
        v.chart = Some(chart);
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            MenuPlugin,
        ));
        app.init_asset::<Image>();
        app.update();
        *app.world_mut().resource_mut::<MenuView>() = MenuView { open: true, ..v };
        app.update();
        app.update();
        let count = |app: &mut App| {
            app.world_mut()
                .query::<&MenuMapImage>()
                .iter(app.world())
                .count()
        };
        assert_eq!(count(&mut app), 1);
        let bars = app
            .world_mut()
            .query::<&MenuChartBar>()
            .iter(app.world())
            .count();
        assert_eq!(bars, 8);
        // A track of one point draws no map.
        app.world_mut().resource_mut::<MenuView>().map = Some(MenuMap {
            track: vec![[47.1, 9.5]],
            ..map
        });
        app.update();
        app.update();
        assert_eq!(count(&mut app), 0);
        app.world_mut().resource_mut::<MenuView>().map = None;
        app.update();
        app.update();
        assert_eq!(count(&mut app), 0);
    }

    #[test]
    fn the_console_takes_the_input_before_the_menu() {
        assert_eq!(InputContext::of(false, false), InputContext::Ride);
        assert_eq!(InputContext::of(false, true), InputContext::Menu);
        assert_eq!(InputContext::of(true, false), InputContext::Console);
        assert_eq!(InputContext::of(true, true), InputContext::Console);
        // The Sharing screen (10D.2): over the ride and the workshop,
        // under the menu and the console.
        let s = |c, m, w| InputContext::with_screens(c, m, true, w);
        assert_eq!(s(false, false, false), InputContext::Sharing);
        assert_eq!(s(false, false, true), InputContext::Sharing);
        assert_eq!(s(false, true, false), InputContext::Menu);
        assert_eq!(s(true, false, false), InputContext::Console);
    }

    /// The rider list's markers (spec §14 Phase 13E, 12F): a unicorn before
    /// a flying rider, the damage dot in its colour after a hurt one.
    #[test]
    fn the_rider_list_draws_its_unicorn_and_dots() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            MenuPlugin,
        ));
        app.init_asset::<Image>();
        app.update();
        *app.world_mut().resource_mut::<MenuView>() = MenuView {
            open: true,
            title: "Riders in this ride".into(),
            items: vec![
                "Nils (you):  km 1.2".into(),
                "Kim:  flying, 20 m ahead".into(),
                "Bot 3:  down, 40 m behind".into(),
                "Back".into(),
            ],
            marks: vec![
                RowMark::default(),
                RowMark {
                    unicorn: true,
                    dot: None,
                    echo: false,
                    cursor: None,
                },
                RowMark {
                    unicorn: false,
                    dot: Some(("■".into(), [0.92, 0.22, 0.2])),
                    echo: false,
                    cursor: Some(2),
                },
            ],
            ..Default::default()
        };
        app.update();
        app.update();
        let w = app.world_mut();
        let unicorns = w
            .query_filtered::<&ImageNode, With<MenuUnicornMark>>()
            .iter(w)
            .count();
        assert_eq!(unicorns, 1);
        let dots: Vec<(String, Color)> = w
            .query_filtered::<(&Text, &TextColor), With<MenuDotMark>>()
            .iter(w)
            .map(|(t, c)| (t.0.clone(), c.0))
            .collect();
        assert_eq!(dots, [("  ■".to_string(), Color::srgb(0.92, 0.22, 0.2))]);
        assert!(crate::font::covers("■▲"));
        // A text field's cursor letter is its own highlighted part.
        let letters: Vec<String> = w
            .query_filtered::<&Text, With<MenuCursorLetter>>()
            .iter(w)
            .map(|t| t.0.clone())
            .collect();
        assert_eq!(letters, ["t"]);
    }

    /// A label cut around its cursor letter keeps its spaces (no-break);
    /// past the end there is nothing to cut.
    #[test]
    fn a_label_is_cut_around_its_cursor_letter() {
        let nb = '\u{a0}';
        assert_eq!(
            cursor_parts("Search places:  Bad _", 20),
            Some((
                format!("Search{nb}places:{nb}{nb}Bad{nb}"),
                "_".into(),
                String::new()
            ))
        );
        assert_eq!(
            cursor_parts("ab c", 2),
            Some(("ab".into(), nb.to_string(), "c".into()))
        );
        assert_eq!(cursor_parts("ab", 2), None);
        assert!(crate::font::covers(&nb.to_string()));
    }

    /// The drawing systems run headless (regression guard: their `Node`
    /// queries must not conflict): a list page with a value row and its
    /// arrows, then the grid with its icons.
    #[test]
    fn the_menu_draws_a_list_and_a_grid_headless() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            MenuPlugin,
        ));
        app.init_asset::<Image>();
        app.update();
        let count = |app: &mut App| {
            let rows = app
                .world_mut()
                .query::<&MenuRow>()
                .iter(app.world())
                .count();
            let icons = app
                .world_mut()
                // The echo test's strips (hidden) are not icons.
                .query_filtered::<&ImageNode, Without<crate::echo_scope::EchoScopeImage>>()
                .iter(app.world())
                .count();
            (rows, icons)
        };
        *app.world_mut().resource_mut::<MenuView>() = MenuView {
            open: true,
            title: "Custom weather: sky".into(),
            items: vec!["Cloud cover:  < 60 % >".into(), "Back".into()],
            dimmed: vec![false, false],
            ..Default::default()
        };
        app.update();
        app.update();
        assert_eq!(count(&mut app), (2, 0));
        let texts = app
            .world_mut()
            .query::<&Text>()
            .iter(app.world())
            .map(|t| t.0.clone())
            .collect::<Vec<_>>();
        assert!(texts.iter().any(|t| t == "<") && texts.iter().any(|t| t == ">"));
        let cells: Vec<GridCell> = ocw_weather::presets::PRESETS
            .iter()
            .map(|p| GridCell {
                label: ocw_weather::presets::title(p.0),
                icon: ocw_weather::presets::preset(p.0).map(|w| ocw_weather::icon::Icon::of(&w)),
                swatch: None,
                marked: p.0 == "rain",
                ..Default::default()
            })
            .chain([GridCell {
                label: "Back".into(),
                ..Default::default()
            }])
            .collect();
        {
            let mut v = app.world_mut().resource_mut::<MenuView>();
            v.title = "Weather presets".into();
            v.items = cells.iter().map(|c| c.label.clone()).collect();
            v.dimmed = Vec::new();
            v.grid = Some(MenuGrid { columns: 5, cells });
        }
        app.update();
        app.update();
        assert_eq!(count(&mut app), (19, 18));
        assert_eq!(
            app.world_mut()
                .query::<&Marked>()
                .iter(app.world())
                .filter(|m| m.0)
                .count(),
            1
        );
    }

    #[test]
    fn ride_input_only_in_the_ride_context() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            crate::console::ConsoleCorePlugin,
            MenuCorePlugin,
        ));
        #[derive(Resource, Default)]
        struct Runs(u32);
        app.init_resource::<Runs>()
            .add_systems(Update, (|mut r: ResMut<Runs>| r.0 += 1).run_if(ride_input));
        app.update();
        assert_eq!(app.world().resource::<Runs>().0, 1);
        app.world_mut().resource_mut::<MenuView>().open = true;
        app.update();
        assert_eq!(*app.world().resource::<InputContext>(), InputContext::Menu);
        assert_eq!(app.world().resource::<Runs>().0, 1);
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .set_open(true);
        app.update();
        assert_eq!(
            *app.world().resource::<InputContext>(),
            InputContext::Console
        );
        app.world_mut().resource_mut::<MenuView>().open = false;
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .set_open(false);
        app.update();
        assert_eq!(app.world().resource::<Runs>().0, 2);
    }
}
