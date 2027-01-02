//! The pages of the simple workshop (spec 14 Phase 4, 4T): the panel at the
//! left of a wide window with the tab's list beside the open page, or under
//! the bike or rider on an upright phone, where the page takes the list's
//! place. `ocw-ui` says what is on it ([`PageView`]); a press, a hover and
//! the keys' marker are all named by the same [`Target`].

use bevy::input::ButtonState;
use bevy::input::mouse::{AccumulatedMouseScroll, MouseButtonInput, MouseScrollUnit};
use bevy::input::touch::{TouchInput, TouchPhase};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use ocw_core::Rgb;

use crate::font::heading;
use crate::thumbs::{THUMB_ASPECT, ThumbKey, Thumbnails};
use crate::workshop::{NumberKey, TapTarget, WorkshopPointer, WorkshopPointerEvent, WorkshopView};

/// What of a page can be pressed; the groups and their choices by their
/// place in the workshop's order, the same on every sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// To the list, or out of the panel.
    Back,
    Tab(usize),
    /// A row of the open tab's list.
    Row(usize),
    /// The rider on the stand's bike.
    OnBike,
    /// The whole room without the panel.
    Room,
    GoRide,
    Choice {
        group: usize,
        at: usize,
    },
    /// The group's next (+1) or previous (−1) sheet of pictures.
    Sheet {
        group: usize,
        by: i32,
    },
    /// Of several colours in one grid: this one.
    Field(usize),
    /// − and + of a value.
    Step {
        group: usize,
        by: i32,
    },
    /// The value itself (the race number's keys).
    Value(usize),
    Repair {
        group: usize,
        at: usize,
    },
    /// The line that unfolds the rest of the page.
    More,
    Buy,
    Sell,
    Undo,
    /// The question's two answers.
    Yes,
    No,
    Key(NumberKey),
}

impl Target {
    /// Its name for the tests and scripts that press it.
    pub fn name(self) -> String {
        let sign = |by: i32| if by < 0 { "prev" } else { "next" };
        match self {
            Self::Back => "back".into(),
            Self::Tab(i) => format!("tab:{i}"),
            Self::Row(i) => format!("row:{i}"),
            Self::OnBike => "on-bike".into(),
            Self::Room => "room".into(),
            Self::GoRide => "ride".into(),
            Self::Choice { group, at } => format!("choice:{group}:{at}"),
            Self::Sheet { group, by } => format!("sheet:{group}:{}", sign(by)),
            Self::Field(g) => format!("field:{g}"),
            Self::Step { group, by } => format!("step:{group}:{}", sign(by)),
            Self::Value(g) => format!("value:{g}"),
            Self::Repair { group, at } => format!("repair:{group}:{at}"),
            Self::More => "more".into(),
            Self::Buy => "buy".into(),
            Self::Sell => "sell".into(),
            Self::Undo => "undo".into(),
            Self::Yes => "yes".into(),
            Self::No => "no".into(),
            Self::Key(k) => k.target(),
        }
    }
}

/// How the word under a picture is meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    On,
    Trying,
    Plain,
    Price,
    Short,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardView {
    /// Its place in the group.
    pub at: usize,
    pub thumb: ThumbKey,
    pub name: String,
    pub word: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldView {
    pub group: usize,
    pub name: String,
    pub colour: Rgb,
    pub on: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SquareView {
    pub at: usize,
    pub colour: Rgb,
    pub on: bool,
    /// "None" or "as it comes": marked with a dash, as it shows the same
    /// colour as another square.
    pub dash: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BlockView {
    /// Pictures, four in a line; more than one sheet has ‹ n / m ›.
    Pictures {
        group: usize,
        title: String,
        cards: Vec<CardView>,
        /// The sheet shown (from 1) and how many there are.
        sheet: (usize, usize),
    },
    /// Colour squares, seven in a line. Several colours share one grid: a
    /// button each, with its colour and its name.
    Colours {
        /// Whose squares they are.
        group: usize,
        title: String,
        /// One: only its name beside the title.
        fields: Vec<FieldView>,
        squares: Vec<SquareView>,
        /// An item among the colours (the self-tinting lens).
        items: Vec<CardView>,
    },
    /// A value with − and +; `part`: how far along its line it is (0 … 1).
    Value {
        group: usize,
        title: String,
        value: String,
        part: Option<f32>,
        /// The value itself can be pressed.
        opens: bool,
    },
    /// Buttons across the page (repairs).
    Buttons(Vec<ButtonView>),
    /// Small lines that only say something.
    Lines(Vec<String>),
    /// The line that unfolds what follows it.
    Fold { label: String, open: bool },
}

/// How a button is meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// The one that goes on.
    Gold,
    Plain,
    /// Says why it cannot be pressed.
    Off,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ButtonView {
    pub target: Target,
    pub label: String,
    pub look: Look,
}

/// The box at the panel's bottom: what was pressed, against what is on; a
/// question; or what just happened.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BoxView {
    pub name: String,
    /// "Now on: Road - climbing": the other bike that gives it up.
    pub place: Option<String>,
    pub compare: String,
    /// Why the last press did nothing (the account's answer).
    pub refused: Option<String>,
    /// "No effect in Profile and Equal races".
    pub note: Option<String>,
    pub buttons: Vec<ButtonView>,
    /// The race number's keys in the buttons' place.
    pub keys: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListRowView {
    pub name: String,
    pub now: String,
    pub swatch: Option<Rgb>,
    pub open: bool,
    /// Something of it is damaged.
    pub damaged: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PageView {
    /// The tabs' names and the open one.
    pub tabs: (Vec<String>, usize),
    pub list: Vec<ListRowView>,
    /// Lines over the list ("Not bought").
    pub above: Vec<String>,
    /// They are no bad news (bought, or still on the way): not in red.
    pub above_plain: bool,
    /// The list's button beside "Go Ride!" ("On the bike").
    pub extra: Option<ButtonView>,
    /// Out of the panel, unless the page around the app has the way back.
    pub back: bool,
    pub go_ride: bool,
    /// The open page's title (`None`: only the list).
    pub title: Option<String>,
    pub hearts: String,
    pub blocks: Vec<BlockView>,
    pub buy: Option<BoxView>,
}

impl PageView {
    /// Everything that can be pressed with what it says, for the browser's
    /// tests.
    pub fn targets(&self) -> Vec<(String, String)> {
        let mut v = Vec::new();
        let mut add = |t: Target, says: &str| v.push((t.name(), says.to_string()));
        for (i, t) in self.tabs.0.iter().enumerate() {
            add(Target::Tab(i), t);
        }
        for (i, r) in self.list.iter().enumerate() {
            add(Target::Row(i), &format!("{}: {}", r.name, r.now));
        }
        for b in &self.blocks {
            let mut cards = |group: usize, cards: &[CardView]| {
                for c in cards {
                    add(
                        Target::Choice { group, at: c.at },
                        format!("{} {}", c.name, c.word).trim(),
                    );
                }
            };
            match b {
                BlockView::Pictures {
                    group, cards: c, ..
                } => cards(*group, c),
                BlockView::Colours {
                    group,
                    fields,
                    squares,
                    items,
                    ..
                } => {
                    cards(*group, items);
                    for f in fields {
                        add(Target::Field(f.group), &f.name);
                    }
                    for s in squares {
                        let t = Target::Choice {
                            group: *group,
                            at: s.at,
                        };
                        add(
                            t,
                            &format!("{}{}", s.colour, if s.on { " on now" } else { "" }),
                        );
                    }
                }
                BlockView::Value { group, value, .. } => add(Target::Value(*group), value),
                BlockView::Buttons(l) => l.iter().for_each(|b| add(b.target, &b.label)),
                BlockView::Fold { label, .. } => add(Target::More, label),
                BlockView::Lines(_) => {}
            }
        }
        for b in self.buy.iter().flat_map(|b| &b.buttons).chain(&self.extra) {
            add(b.target, &b.label);
        }
        v
    }
}

/// An upright window has the panel under the rider, from this part of the
/// height on.
pub const UPRIGHT_TOP: f32 = 0.38;
/// A phone on its side: the panel at the left, this wide (px).
const SIDE_W: f32 = 386.0;
/// A window lower than this is one.
const SIDE_BELOW: f32 = 500.0;

/// Use one panel whenever two columns would cover the model. The mirror
/// camera caps the space reserved for the panel at 60% of the window.
pub fn on_phone(size: Vec2) -> bool {
    size.y < SIDE_BELOW || WIDE_RIGHT * size.y > 0.6 * 720.0 * size.x
}

/// Use extra space for readable cards in large portrait and square
/// windows. Keep finger targets at their original size on small screens.
/// Drawing, hit testing and the mirror must agree on the panel's edge.
fn panel_scale(size: Vec2) -> f32 {
    if !on_phone(size) {
        size.y / 720.0
    } else if size.y > size.x {
        (size.x / 400.0).min(size.y / 810.0).clamp(1.0, 2.5)
    } else {
        (size.x * 0.50 / SIDE_W).min(size.y / 720.0).clamp(1.0, 2.5)
    }
}

/// In a small landscape window leave the same share for the rider
/// that the camera uses. Preserve the size of the buttons.
fn side_width(size: Vec2) -> f32 {
    SIDE_W.min(0.6 * size.x / panel_scale(size))
}

/// A single panel at the side: its share of the window's width.
pub fn side_share(size: Vec2) -> Option<f32> {
    (size.x >= size.y && on_phone(size))
        .then(|| side_width(size) * panel_scale(size) / size.x.max(1.0))
}

/// Whether `at` (window px) is on the panel of a window of `size`, with a
/// `page` open or only the list.
pub fn on_panel(size: Vec2, at: Vec2, page: bool) -> bool {
    if size.y > size.x {
        at.y > size.y * UPRIGHT_TOP
    } else {
        let width = if on_phone(size) {
            side_width(size)
        } else if page {
            WIDE_RIGHT
        } else {
            LIST_RIGHT
        };
        at.x < width * panel_scale(size)
    }
}

/// The panel's right edge on a wide window (logical px at 720 px height),
/// with a page open and with only the list.
pub const WIDE_RIGHT: f32 = 643.0;
pub const LIST_RIGHT: f32 = 16.0 + LIST_W + 2.0;

/// A letter's width in the UI font, in font sizes (every letter has the
/// same).
const LETTER: f32 = 0.6;
/// The list's width, a row's second line and the word under a picture.
const LIST_W: f32 = 252.0;
const NOW_FONT: f32 = 11.5;
const WORD_FONT: f32 = 12.0;
/// The page's padding at each side, wide and upright.
const PAGE_SIDE: [f32; 2] = [13.0, 9.0];
const GAP: f32 = 4.0;
const MORE_FONT: f32 = 11.5;
const LINES_FONT: f32 = 12.0;
/// The hearts on the panel and in the room.
const HEARTS_FONT: f32 = 16.0;

/// Their size in a window of `size` (logical px): the panel's parts grow
/// with a wide window's height, on a phone they stay.
pub fn hearts_px(size: Vec2) -> f32 {
    HEARTS_FONT * panel_scale(size)
}

fn letters(width: f32, font: f32) -> usize {
    (width / (font * LETTER)) as usize
}

/// The page's inner width: on a wide window, or on a phone `upright` px
/// wide.
fn page_width(upright: Option<f32>) -> f32 {
    match upright {
        // (The panel's and the list's borders.)
        None => WIDE_RIGHT - 16.0 - 2.0 - LIST_W - 2.0 * PAGE_SIDE[0],
        Some(w) => w - 2.0 * PAGE_SIDE[1],
    }
}

/// The letters a list row's second line has room for, with a colour square
/// beside it or without.
pub fn row_letters(square: bool) -> usize {
    // The list's padding and border; the row's; the arrow with its gap.
    let row = LIST_W - 19.0 - 22.0 - (18.0 * LETTER + 8.0);
    letters(row - if square { 26.0 + 8.0 } else { 0.0 }, NOW_FONT)
}

/// The letters the word under a picture has room for.
pub fn word_letters(upright: Option<f32>) -> usize {
    // A card's border and padding.
    letters((page_width(upright) - 3.0 * GAP) / 4.0 - 8.0, WORD_FONT)
}

/// The letters the page's last line has room for beside its arrow.
pub fn more_letters(upright: Option<f32>) -> usize {
    letters(page_width(upright) - 20.0 - 8.0 - 16.0 * LETTER, MORE_FONT)
}

/// Pictures on one sheet: hair has more lines, as faces are all it shows.
pub fn per_sheet(upright: bool, hair: bool) -> usize {
    4 * match (upright, hair) {
        (true, false) => 1,
        (true, true) | (false, false) => 2,
        (false, true) => 4,
    }
}

/// How high the parts of a page are (px).
#[derive(Clone, Copy)]
struct Fit {
    /// The pictures' height (as wide as the card): so that all of the Jersey page is in sight on a wide
    /// window while something is tried on, the race number on an upright
    /// phone, and the colours on one on its side.
    picture: f32,
    /// ‹ and › of the sheets, a colour's button, a colour's square.
    sheet: f32,
    field: f32,
    square: f32,
    value: f32,
    fold: f32,
}

const WIDE: Fit = Fit {
    picture: 51.0,
    sheet: 26.0,
    field: 35.0,
    square: 44.0,
    value: 34.0,
    fold: 36.0,
};
const UPRIGHT: Fit = Fit {
    picture: 50.0,
    sheet: 40.0,
    field: 40.0,
    square: 44.0,
    value: 44.0,
    fold: 44.0,
};
const ON_SIDE: Fit = Fit {
    picture: 40.0,
    sheet: 32.0,
    field: 36.0,
    square: 36.0,
    value: 40.0,
    fold: 40.0,
};

const PANEL: Color = Color::srgb(0.108, 0.113, 0.128);
const CARD: Color = Color::srgb(0.165, 0.17, 0.19);
const DARK: Color = Color::srgb(0.06, 0.063, 0.075);
const CHOSEN: Color = Color::srgb(0.355, 0.29, 0.11);
const GOLD: Color = Color::srgb(0.97, 0.765, 0.26);
const FITTING: Color = Color::srgb(0.27, 0.86, 0.75);
const FITTING_BG: Color = Color::srgb(0.07, 0.235, 0.215);
const PREVIEW: Color = Color::srgb(0.48, 0.81, 1.0);
const LINE: Color = Color::srgb(0.27, 0.28, 0.31);
const DIM: Color = Color::srgb(0.72, 0.73, 0.76);
const HEARTS: Color = Color::srgb(1.0, 0.5, 0.6);
const DAMAGE: Color = Color::srgb(0.95, 0.35, 0.3);

/// The marker's ring.
const RING: Color = Color::WHITE;
/// Its width with the gap to what it is round (px).
const RING_W: f32 = 3.0;

#[derive(Component)]
struct PageRoot;

#[derive(Component)]
struct PreviewStrip;
#[derive(Component)]
struct PreviewLabel;
#[derive(Component)]
struct FrontLight;
/// What a node is for the pointer.
#[derive(Component)]
pub(crate) struct Pressed(pub(crate) Target);
/// The panel (and what else lies over the scene): a press there is not the
/// scene's.
#[derive(Component)]
struct Panel;
/// The part of the page that scrolls.
#[derive(Component)]
struct Scrolled;
/// The line under it that says when it goes on below.
#[derive(Component)]
struct GoesOn;

/// Its height and the space above it (px): nothing lies under it.
const SIGN: f32 = 16.0;

/// The pointer on the panel. The nodes are made anew when the page
/// changes, so a press is remembered by its [`Target`], not by its node.
#[derive(Resource, Debug, Default)]
pub struct PagePointer {
    owned: bool,
    down: Option<Down>,
    last_touch: Option<f64>,
    cursor: Option<Vec2>,
    hover: Option<Target>,
    /// Only a pointer that comes to rest on a choice previews it.
    pending: Option<(Target, f64)>,
    /// The scrolled page and how far (UI px).
    page: String,
    offset: f32,
    /// The page is longer than its place: the sign has its line.
    scrolls: bool,
    /// The marker to bring into view after the next layout.
    reveal: Option<Target>,
    /// Nothing was scrolled by hand since.
    brought: bool,
    focus: Option<Target>,
}

#[derive(Debug, Clone, Copy)]
struct Down {
    /// The finger (none: the mouse).
    finger: Option<u64>,
    target: Option<Target>,
    start: Vec2,
    last: Vec2,
    /// On what scrolls.
    scrolls: bool,
    dragged: bool,
}

/// Time over a choice before a mouse sweep becomes a preview.
const PREVIEW_DELAY_S: f64 = 0.14;

impl PagePointer {
    /// A fast sweep over the grid should not rebuild the rider at each
    /// crossed card. A click is always immediate. Only a fresh movement
    /// may take the marker back from the keyboard or gamepad.
    fn moved_to(&mut self, to: Option<Target>, now: f64) -> Option<WorkshopPointerEvent> {
        if self.hover == to {
            return None;
        }
        self.hover = to;
        self.pending = None;
        if let Some(t @ Target::Choice { .. }) = to {
            self.pending = Some((t, now + PREVIEW_DELAY_S));
            None
        } else {
            Some(WorkshopPointerEvent::PageHover(to))
        }
    }

    fn rested(&mut self, now: f64) -> Option<WorkshopPointerEvent> {
        let (target, due) = self.pending?;
        if now < due {
            return None;
        }
        self.pending = None;
        Some(WorkshopPointerEvent::PageHover(Some(target)))
    }

    fn cancel(&mut self) {
        self.down = None;
        self.take_focus();
    }

    /// Keyboard and controller input can leave the marker in the same
    /// place (e.g. at the edge). It still takes priority over a timer.
    pub fn take_focus(&mut self) {
        self.hover = None;
        self.pending = None;
    }

    /// Do not clear the last preview while the next one is settling.
    /// A press still goes straight to the card under the pointer.
    pub fn preview_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// The panel has the pointer this frame: the scene behind it neither
    /// turns nor zooms nor takes a tap.
    pub fn owns_input(&self) -> bool {
        self.owned
    }

    /// With the pointer on the panel (for the apps' tests).
    #[doc(hidden)]
    pub fn owning() -> Self {
        Self {
            owned: true,
            ..Self::default()
        }
    }
}

/// A press that moves further than this scrolls and presses nothing (px).
const SLOP_PX: f32 = 12.0;
const WHEEL_LINE_PX: f32 = 40.0;

pub struct WorkshopPagePlugin;

impl Plugin for WorkshopPagePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PagePointer>()
            .add_message::<TouchInput>()
            .add_message::<MouseButtonInput>()
            .add_systems(PreUpdate, page_pointer.after(bevy::input::InputSystems))
            .add_systems(
                Update,
                (draw_page, front_light, mark)
                    .chain()
                    .after(super::workshop::WorkshopDrawSet),
            )
            // After the layout, so the sign is there with the page.
            .add_systems(
                PostUpdate,
                (reveal, goes_on)
                    .chain()
                    .after(bevy::ui::UiSystems::PostLayout),
            );
    }
}

/// A node's place on the window (logical px), through the UI's own scale.
fn on_window(node: &ComputedNode, at: &UiGlobalTransform, k: f32, offset: Vec2) -> Rect {
    Rect::from_center_size(at.translation * k + offset, node.size() * k)
}

type Placed = (&'static ComputedNode, &'static UiGlobalTransform);

/// Mouse and fingers on the panel → presses, hovers and scrolling.
#[allow(clippy::too_many_arguments, clippy::type_complexity)] // a Bevy system
fn page_pointer(
    time: Res<Time>,
    mut touches: MessageReader<TouchInput>,
    mut clicks: MessageReader<MouseButtonInput>,
    wheel: Option<Res<AccumulatedMouseScroll>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    (safe, ui_scale): (
        Option<Res<crate::safe_area::SafeArea>>,
        Option<Res<UiScale>>,
    ),
    view: Res<WorkshopView>,
    mut st: ResMut<PagePointer>,
    mut out: ResMut<WorkshopPointer>,
    targets: Query<(Entity, &Pressed, Placed)>,
    panels: Query<Placed, With<Panel>>,
    scrolled: Query<(Entity, Placed), With<Scrolled>>,
    parents: Query<&ChildOf>,
) {
    let now = time.elapsed_secs_f64();
    let touches: Vec<TouchInput> = touches.read().cloned().collect();
    let clicks: Vec<MouseButtonInput> = clicks.read().cloned().collect();
    let st = &mut *st;
    if !touches.is_empty() {
        st.last_touch = Some(now);
    }
    st.owned = st.down.is_some();
    let Some(w) = windows
        .single()
        .ok()
        .filter(|_| !view.under_menu && (view.page.is_some() || view.back))
    else {
        st.cancel();
        st.cursor = None;
        st.owned = false;
        return;
    };
    let scale = ui_scale.map_or(1.0, |u| u.0);
    let offset = crate::safe_area::ui_offset(Some(w), safe.as_deref());
    let rect = |(n, t): (&ComputedNode, &UiGlobalTransform)| {
        on_window(n, t, (n.inverse_scale_factor() * scale).max(1e-3), offset)
    };
    let (page, content) = scrolled.single().map_or((None, 0.0), |(e, (n, t))| {
        let k = n.inverse_scale_factor();
        let more = (n.content_size().y - n.size().y).max(0.0) * k;
        (Some((e, rect((n, t)))), more)
    });
    let on_page = |q: Vec2| page.is_some_and(|(_, r)| r.contains(q));
    // The smallest one under the pointer; on the page only where it shows.
    let hit = |q: Vec2| {
        targets
            .iter()
            .filter(|(e, _, p)| {
                rect(*p).contains(q)
                    && (on_page(q)
                        || !page.is_some_and(|(s, _)| parents.iter_ancestors(*e).any(|a| a == s)))
            })
            .min_by(|a, b| {
                let area = |p| {
                    let r: Rect = rect(p);
                    r.width() * r.height()
                };
                area(a.2).total_cmp(&area(b.2))
            })
            .map(|(_, t, _)| t.0)
    };
    let on_panel = |q: Vec2| panels.iter().any(|p| rect(p).contains(q)) || hit(q).is_some();
    let cursor = w.cursor_position();
    // A window can lose the release event. Do not complete that
    // press on a different item when the pointer comes back.
    if cursor.is_none() && st.cursor.is_some() {
        if st.down.is_some_and(|d| d.finger.is_none()) {
            st.down = None;
        }
        if st.hover.take().is_some() {
            out.0.push(WorkshopPointerEvent::PageHover(None));
        }
        st.pending = None;
    }
    let mut events: Vec<(Option<u64>, TouchPhase, Vec2)> = touches
        .iter()
        .map(|t| (Some(t.id), t.phase, t.position))
        .collect();
    // (Not a phone's emulated mouse just after a touch.)
    let mouse = st.last_touch.is_none_or(|t| now - t > 0.5);
    if let Some(at) = cursor.filter(|_| mouse) {
        if st.down.is_some_and(|d| d.finger.is_none()) {
            events.push((None, TouchPhase::Moved, at));
        }
        for c in clicks.iter().filter(|c| c.button == MouseButton::Left) {
            let phase = match c.state {
                ButtonState::Pressed => TouchPhase::Started,
                ButtonState::Released => TouchPhase::Ended,
            };
            events.push((None, phase, at));
        }
    }
    let mut scroll = 0.0;
    for (finger, phase, at) in events {
        if phase == TouchPhase::Started {
            st.pending = None;
            if st.down.is_none() && on_panel(at) {
                st.owned = true;
                st.down = Some(Down {
                    finger,
                    target: hit(at),
                    start: at,
                    last: at,
                    scrolls: on_page(at),
                    dragged: false,
                });
            }
            continue;
        }
        let Some(d) = st.down.as_mut().filter(|d| d.finger == finger) else {
            continue;
        };
        d.dragged |= d.start.distance(at) > SLOP_PX;
        if d.dragged && d.scrolls {
            scroll -= at.y - d.last.y;
        }
        d.last = at;
        if phase == TouchPhase::Moved {
            continue;
        }
        let d = *d;
        st.down = None;
        if phase == TouchPhase::Ended
            && !d.dragged
            && let Some(t) = d.target.filter(|t| hit(at) == Some(*t))
        {
            // The mouse can jump straight to a new card and click it
            // within a frame. Track that card so returning to the
            // previous one still counts as a fresh hover.
            st.hover = finger.is_none().then_some(t);
            // (Without the panel it is the room's own button.)
            out.0.push(if view.page.is_none() && t == Target::Back {
                WorkshopPointerEvent::Back
            } else {
                WorkshopPointerEvent::Page(t)
            });
        }
    }
    if let Some(at) = cursor.filter(|_| mouse) {
        if on_panel(at) {
            st.owned = true;
            if let Some(m) = &wheel
                && m.delta.y != 0.0
            {
                scroll -= match m.unit {
                    MouseScrollUnit::Line => m.delta.y * WHEEL_LINE_PX,
                    MouseScrollUnit::Pixel => m.delta.y,
                };
            }
        }
        let moved = st.cursor.is_some_and(|p| p != at);
        st.cursor = Some(at);
        let release = clicks.iter().any(|c| c.button == MouseButton::Left);
        if st.down.is_none() && !release && scroll == 0.0 {
            if moved && let Some(e) = st.moved_to(hit(at), now) {
                out.0.push(e);
            }
            if let Some((t, _)) = st.pending {
                // A reflow or keyboard action may have taken that slot.
                if hit(at) != Some(t) {
                    st.hover = None;
                    st.pending = None;
                } else if let Some(e) = st.rested(now) {
                    out.0.push(e);
                }
            }
        }
    } else {
        st.cursor = cursor;
        st.pending = None;
    }
    if scroll != 0.0 {
        if st.hover.take().is_some() {
            out.0.push(WorkshopPointerEvent::PageHover(None));
        }
        st.pending = None;
        if let Some(d) = &mut st.down {
            d.dragged = true;
        }
        st.offset = (st.offset + scroll / scale).clamp(0.0, content);
        st.reveal = None;
        st.brought = false;
    }
}

/// Scrolls the marker into view once its page is laid out.
fn reveal(
    mut st: ResMut<PagePointer>,
    mut page: Query<
        (
            Entity,
            &ComputedNode,
            &UiGlobalTransform,
            &mut ScrollPosition,
        ),
        With<Scrolled>,
    >,
    targets: Query<(Entity, &Pressed, &ComputedNode, &UiGlobalTransform)>,
    parents: Query<&ChildOf>,
) {
    let Ok((e, n, t, mut pos)) = page.single_mut() else {
        return;
    };
    if n.size().y <= 0.0 {
        return;
    }
    let k = n.inverse_scale_factor();
    let most = (n.content_size().y - n.size().y).max(0.0) * k;
    if let Some(want) = st.reveal.take()
        && let Some((_, _, tn, tt)) = targets
            .iter()
            .find(|(x, p, ..)| p.0 == want && parents.iter_ancestors(*x).any(|a| a == e))
    {
        let half = (n.size().y - tn.size().y) * 0.5;
        // (With a line's room for its title above; the ring's below.)
        let above = (half - 26.0 / k).max(0.0);
        let below = (half - 4.0 / k).max(0.0);
        let off = tt.translation.y - t.translation.y;
        let by = if off < -above {
            off + above
        } else if off > below {
            off - below
        } else {
            0.0
        };
        st.offset += by * k;
    }
    st.offset = st.offset.clamp(0.0, most);
    if pos.y != st.offset {
        pos.y = st.offset;
    }
}

/// The ring round what the keys and the pad are on.
fn mark(
    view: Res<WorkshopView>,
    mut q: Query<(&Pressed, &mut Outline)>,
    mut strips: Query<&mut Node, With<PreviewStrip>>,
    mut labels: Query<&mut Text, With<PreviewLabel>>,
) {
    let preview = view.page_preview.as_deref();
    for mut n in &mut strips {
        let display = sign_display(preview.is_some());
        if n.display != display {
            n.display = display;
        }
    }
    if let Some(text) = preview {
        for mut label in &mut labels {
            if label.0 != text {
                label.0 = text.into();
            }
        }
    }
    let ring = if preview.is_some() { PREVIEW } else { RING };
    let on = view.page_focus.filter(|(_, shown)| *shown).map(|(t, _)| t);
    for (p, mut o) in &mut q {
        let c = if on == Some(p.0) { ring } else { Color::NONE };
        if o.color != c {
            o.color = c;
        }
    }
}

/// Logical window px as UI values, whatever the UI's scale.
#[derive(Clone, Copy)]
struct Px(f32);

impl Px {
    fn v(self, x: f32) -> Val {
        Val::Px(x / self.0)
    }
    fn all(self, x: f32) -> UiRect {
        UiRect::all(self.v(x))
    }
    fn round(self, x: f32) -> BorderRadius {
        BorderRadius::all(self.v(x))
    }
    fn font(self, x: f32) -> TextFont {
        TextFont {
            font_size: FontSize::Px(x / self.0),
            ..default()
        }
    }
    fn head(self, x: f32) -> TextFont {
        heading(FontSize::Px(x / self.0))
    }
}

fn rgb(c: Rgb) -> Color {
    let [r, g, b] = c.channels();
    Color::srgb_u8(r, g, b)
}

/// The light in front of the rider while a page shows (the plan's: the
/// room's lamps leave the face dark).
fn front_light(
    mut commands: Commands,
    view: Res<WorkshopView>,
    mut light: Query<(Entity, &mut Transform, &mut PointLight), With<FrontLight>>,
) {
    let lit = view.page.is_some() && view.rider.as_ref().is_some_and(|r| !r.on_stand);
    // Offset the existing lamp from the lens like a portrait key. A
    // fixed direction in the camera frame keeps the eyes and cheekbones
    // readable while moving between a head shot and the full mirror.
    let back = view.eye - view.target;
    let distance = back.length().clamp(0.6, 3.2);
    let side = Vec3::Y.cross(back).normalize_or_zero();
    let dir = (back.normalize_or_zero() + Vec3::Y * 0.58 - side * 0.76).normalize_or(Vec3::Y);
    let power = 10_400.0 * distance * distance;
    let at = Transform::from_translation(view.target + dir * distance);
    match (light.single_mut(), lit) {
        (Ok((e, ..)), false) => commands.entity(e).despawn(),
        (Ok((_, mut t, mut l)), true) => {
            t.set_if_neq(at);
            if l.intensity != power {
                l.intensity = power;
            }
        }
        (Err(_), true) => {
            commands.spawn((
                PointLight {
                    intensity: power,
                    range: 5.0,
                    color: Color::srgb(1.0, 0.985, 0.965),
                    radius: 0.28,
                    shadow_maps_enabled: false,
                    ..default()
                },
                at,
                bevy::camera::visibility::RenderLayers::layer(super::workshop::LAYER),
                FrontLight,
            ));
        }
        (Err(_), false) => {}
    }
}

/// How far below the page's lower edge it must go on for the sign (px of
/// the screen).
const HIDDEN_MIN: f32 = 6.0;

/// Whether a page of `content` height, scrolled down by `at`, goes on below
/// a window of `height`.
fn hidden_below(content: f32, height: f32, at: f32) -> bool {
    content - height - at > HIDDEN_MIN
}

/// The sign has its line while the page is longer than its place, and says
/// so while there is more below.
fn goes_on(
    mut st: ResMut<PagePointer>,
    page: Query<(&ComputedNode, &ScrollPosition), With<Scrolled>>,
    mut sign: Query<(&mut Node, &mut Visibility, &ComputedNode), With<GoesOn>>,
) {
    let (Ok((n, at)), Ok((mut line, mut v, own))) = (page.single(), sign.single_mut()) else {
        return;
    };
    if n.size().y <= 0.0 {
        return;
    }
    let (content, height) = (n.content_size().y, n.size().y);
    // (Against the place with the sign's line, so that it does not come and
    // go by itself.)
    let scrolls = hidden_below(content, height + own.size().y, 0.0);
    if st.scrolls != scrolls {
        st.scrolls = scrolls;
        line.display = sign_display(scrolls);
        // The sign's line takes some of the place: the marker may lie under
        // it now.
        if st.brought {
            st.reveal = st.focus;
        }
    }
    let at = at.y / n.inverse_scale_factor();
    v.set_if_neq(if hidden_below(content, height, at) {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    });
}

fn sign_display(shown: bool) -> Display {
    if shown { Display::Flex } else { Display::None }
}

#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
fn draw_page(
    mut commands: Commands,
    view: Res<WorkshopView>,
    old: Query<Entity, With<PageRoot>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    ui_scale: Option<Res<UiScale>>,
    mut thumbs: ResMut<Thumbnails>,
    mut images: ResMut<Assets<Image>>,
    mut st: ResMut<PagePointer>,
    mut last: Local<Option<(PageView, Vec2, f32)>>,
) {
    let Some(p) = view.page.as_ref().filter(|_| !view.under_menu) else {
        if last.take().is_some() {
            old.iter().for_each(|e| commands.entity(e).despawn());
            st.page.clear();
        }
        return;
    };
    let size = windows.single().map_or(Vec2::new(1280.0, 720.0), |w| {
        Vec2::new(w.width(), w.height())
    });
    let k = ui_scale.map_or(1.0, |s| s.0);
    // Another page starts at its top, or where the marker is.
    let title = format!("{:?}{}", p.title, p.tabs.1);
    let other = st.page != title;
    if other {
        st.page = title;
        st.cancel();
        st.offset = 0.0;
    }
    let focus = view.page_focus.map(|f| f.0);
    if other || st.focus != focus {
        st.focus = focus;
        st.pending = None;
        if other || focus != st.hover {
            st.reveal = focus;
            st.brought = true;
        }
    }
    let now = (p.clone(), size, k);
    if last.as_ref() == Some(&now) {
        return;
    }
    *last = Some(now);
    old.iter().for_each(|e| commands.entity(e).despawn());
    let upright = size.y > size.x;
    let phone = on_phone(size);
    let mut fit = match (phone, upright) {
        (true, true) => UPRIGHT,
        (true, false) => ON_SIDE,
        _ => WIDE,
    };
    let side = side_width(size);
    if phone {
        // Fit all four columns even on a narrow phone. Allow for
        // the border and padding on each card, as in word_letters.
        let width = if upright {
            size.x / panel_scale(size)
        } else {
            side
        };
        let cell = (page_width(Some(width)) - 3.0 * GAP) / 4.0;
        fit.picture = fit.picture.min(((cell - 8.0) / THUMB_ASPECT).max(1.0));
    }
    let u = Px(k / panel_scale(size));
    let at = Scroll {
        at: st.offset,
        sign: st.scrolls,
    };
    let mut pic = |t: &ThumbKey| thumbs.picture(t, &mut images);
    let root = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
                ..default()
            },
            GlobalZIndex(60),
            Pickable::IGNORE,
            PageRoot,
        ))
        .id();
    let mut root = commands.entity(root);
    if p.title.is_some() {
        root.with_children(|r| preview_strip(r, u, upright, phone.then_some(side)));
    }
    if phone {
        root.with_children(|r| {
            hearts_chip(r, u, &p.hearts);
            // Over the scene: the list's way out and *Room*; a page's *On the
            // bike*.
            r.spawn(Node {
                position_type: PositionType::Absolute,
                left: u.v(if upright { 10.0 } else { side + 10.0 }),
                // (Under the version in the web apps' top corner.)
                top: u.v(if upright { 18.0 } else { 10.0 }),
                column_gap: u.v(8.0),
                ..default()
            })
            .with_children(|h| {
                if p.title.is_none() {
                    if p.back {
                        chip(h, u, "‹ Back", 44.0, 15.0, Target::Back);
                    }
                    chip(h, u, "Room", 44.0, 15.0, Target::Room);
                } else if let Some(b) = &p.extra {
                    chip(h, u, &b.label, 44.0, 15.0, b.target);
                }
            });
            r.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0),
                    right: if upright { px(0) } else { auto() },
                    width: if upright { auto() } else { u.v(side) },
                    top: percent(if upright { UPRIGHT_TOP * 100.0 } else { 0.0 }),
                    bottom: px(0),
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::axes(u.v(PAGE_SIDE[1]), u.v(6.0)),
                    border: if upright {
                        UiRect::top(u.v(1.0))
                    } else {
                        UiRect::right(u.v(1.0))
                    },
                    border_radius: if upright {
                        BorderRadius::top(u.v(14.0))
                    } else {
                        BorderRadius::right(u.v(14.0))
                    },
                    row_gap: u.v(4.0),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(LINE),
                Panel,
            ))
            .with_children(|c| {
                let Some(title) = &p.title else {
                    tabs(c, u, p, 44.0);
                    scrolling(c, u, at, |c| rows(c, u, p, [52.0; 2]));
                    feet(c, u, p);
                    return;
                };
                c.spawn(Node {
                    align_items: AlignItems::Center,
                    column_gap: u.v(12.0),
                    flex_shrink: 0.0,
                    ..default()
                })
                .with_children(|h| {
                    let back = format!("‹ {}", p.tabs.0[p.tabs.1]);
                    button(h, u, &back, 40.0, 15.0, Target::Back);
                    h.spawn((Text::new(title), u.head(22.0), TextColor(Color::WHITE)));
                });
                page_body(c, u, p, at, fit, &mut pic);
            });
        });
        return;
    }
    root.with_children(|r| {
        r.spawn(Node {
            position_type: PositionType::Absolute,
            right: u.v(16.0),
            top: u.v(16.0),
            ..default()
        })
        .with_children(|h| chip(h, u, "Room", 34.0, 14.0, Target::Room));
        r.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: u.v(16.0),
                top: u.v(16.0),
                bottom: u.v(16.0),
                width: u.v(if p.title.is_some() {
                    WIDE_RIGHT - 16.0
                } else {
                    LIST_W + 2.0
                }),
                border: u.all(1.0),
                border_radius: u.round(8.0),
                ..default()
            },
            BackgroundColor(PANEL),
            BorderColor::all(LINE),
            Panel,
        ))
        .with_children(|c| {
            c.spawn((
                Node {
                    width: u.v(LIST_W),
                    flex_shrink: 0.0,
                    height: percent(100),
                    flex_direction: FlexDirection::Column,
                    padding: u.all(9.0),
                    border: UiRect::right(u.v(1.0)),
                    row_gap: u.v(4.0),
                    ..default()
                },
                BorderColor::all(if p.title.is_some() { LINE } else { Color::NONE }),
            ))
            .with_children(|c| {
                c.spawn(Node {
                    min_height: u.v(34.0),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    flex_shrink: 0.0,
                    ..default()
                })
                .with_children(|h| {
                    if p.back {
                        button(h, u, "‹ Back", 34.0, 14.0, Target::Back);
                    } else {
                        h.spawn(Node::default());
                    }
                    h.spawn((Text::new(&p.hearts), u.font(HEARTS_FONT), TextColor(HEARTS)));
                });
                tabs(c, u, p, 36.0);
                // (Lower under a long line, the buttons stay where they are.)
                rows(c, u, p, [48.0, 64.0]);
                c.spawn(Node {
                    flex_grow: 1.0,
                    ..default()
                });
                feet(c, u, p);
            });
            let Some(title) = &p.title else { return };
            c.spawn(Node {
                flex_grow: 1.0,
                min_width: px(0),
                height: percent(100),
                flex_direction: FlexDirection::Column,
                padding: UiRect::axes(u.v(PAGE_SIDE[0]), u.v(9.0)),
                row_gap: u.v(4.0),
                ..default()
            })
            .with_children(|c| {
                c.spawn((
                    Text::new(title),
                    u.head(23.0),
                    TextColor(Color::WHITE),
                    Node {
                        flex_shrink: 0.0,
                        ..default()
                    },
                ));
                page_body(c, u, p, at, fit, &mut pic);
            });
        });
    });
}

/// Anchor to the model's side of the window, outside the scrolling
/// panel. Toggling this strip cannot move any button under the pointer.
fn preview_strip(root: &mut ChildSpawnerCommands, u: Px, upright: bool, side: Option<f32>) {
    let left = if upright {
        0.0
    } else {
        side.unwrap_or(WIDE_RIGHT)
    };
    root.spawn((
        Node {
            position_type: PositionType::Absolute,
            left: u.v(left + 8.0),
            right: u.v(8.0),
            bottom: if upright {
                percent(100.0 - UPRIGHT_TOP * 100.0)
            } else {
                u.v(18.0)
            },
            justify_content: JustifyContent::Center,
            display: Display::None,
            ..default()
        },
        PreviewStrip,
        Pickable::IGNORE,
    ))
    .with_children(|c| {
        c.spawn((
            Node {
                column_gap: u.v(9.0),
                padding: UiRect::axes(u.v(12.0), u.v(7.0)),
                align_items: AlignItems::Center,
                border_radius: u.round(7.0),
                ..default()
            },
            BackgroundColor(DARK.with_alpha(0.94)),
        ))
        .with_children(|row| {
            row.spawn((Text::new("Preview"), u.head(15.0), TextColor(PREVIEW)));
            row.spawn((
                Text::default(),
                u.font(if side.is_some() { 11.5 } else { 13.0 }),
                TextColor(Color::WHITE),
                PreviewLabel,
            ));
        });
    });
}

/// Makes a node one that can be pressed.
fn presses(e: &mut EntityCommands, u: Px, t: Target) {
    e.insert((
        Pressed(t),
        TapTarget(t.name()),
        Outline::new(u.v(RING_W - 1.0), u.v(1.0), Color::NONE),
    ));
}

fn hearts_chip(c: &mut ChildSpawnerCommands, u: Px, hearts: &str) {
    if hearts.is_empty() {
        return;
    }
    c.spawn((
        Node {
            position_type: PositionType::Absolute,
            right: u.v(10.0),
            top: u.v(12.0),
            padding: UiRect::axes(u.v(12.0), u.v(6.0)),
            border_radius: u.round(6.0),
            ..default()
        },
        BackgroundColor(PANEL.with_alpha(0.9)),
        children![(Text::new(hearts), u.font(HEARTS_FONT), TextColor(HEARTS))],
    ));
}

/// A button over the scene, dark behind its words.
fn chip(c: &mut ChildSpawnerCommands, u: Px, text: &str, height: f32, font: f32, t: Target) {
    c.spawn((
        Node {
            border_radius: u.round(7.0),
            ..default()
        },
        BackgroundColor(PANEL.with_alpha(0.9)),
    ))
    .with_children(|c| button(c, u, text, height, font, t));
}

fn button(c: &mut ChildSpawnerCommands, u: Px, text: &str, height: f32, font: f32, t: Target) {
    let mut b = c.spawn((
        Node {
            min_height: u.v(height),
            min_width: u.v(height),
            padding: UiRect::horizontal(u.v(11.0)),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            border: u.all(1.0),
            border_radius: u.round(7.0),
            flex_shrink: 0.0,
            ..default()
        },
        BackgroundColor(LINE.with_alpha(0.7)),
        BorderColor::all(LINE),
        children![(
            Text::new(text),
            u.font(font),
            TextColor(Color::WHITE),
            TextLayout::no_wrap()
        )],
    ));
    presses(&mut b, u, t);
}

/// The letters of a button of this height.
fn face(height: f32) -> f32 {
    if height < 40.0 { 13.0 } else { 16.0 }
}

fn wide_button(c: &mut ChildSpawnerCommands, u: Px, b: &ButtonView, height: f32, font: f32) {
    let (fill, text) = match b.look {
        Look::Gold => (GOLD, DARK),
        Look::Plain => (LINE, Color::WHITE),
        Look::Off => (LINE.with_alpha(0.6), DIM),
    };
    let mut e = c.spawn((
        Node {
            flex_grow: 1.0,
            flex_basis: px(0),
            height: u.v(height),
            flex_shrink: 0.0,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            border_radius: u.round(6.0),
            ..default()
        },
        BackgroundColor(fill),
        children![(
            Text::new(&b.label),
            u.font(font),
            TextColor(text),
            TextLayout::no_wrap()
        )],
    ));
    presses(&mut e, u, b.target);
}

fn tabs(c: &mut ChildSpawnerCommands, u: Px, p: &PageView, height: f32) {
    c.spawn((
        Node {
            margin: UiRect::vertical(u.v(5.0)),
            padding: u.all(2.0),
            border_radius: u.round(7.0),
            flex_shrink: 0.0,
            ..default()
        },
        BackgroundColor(DARK),
    ))
    .with_children(|t| {
        for (i, name) in p.tabs.0.iter().enumerate() {
            let on = i == p.tabs.1;
            let mut e = t.spawn((
                Node {
                    flex_grow: 1.0,
                    height: u.v(height),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    border_radius: u.round(6.0),
                    ..default()
                },
                BackgroundColor(if on { GOLD } else { Color::NONE }),
                children![(
                    Text::new(name),
                    u.font(14.0),
                    TextColor(if on { DARK } else { Color::WHITE })
                )],
            ));
            presses(&mut e, u, Target::Tab(i));
        }
    });
}

/// The tab's rows, under what stands above them; `heights`: how low a row
/// may get, and what it has with room for it.
fn rows(c: &mut ChildSpawnerCommands, u: Px, p: &PageView, heights: [f32; 2]) {
    let [least, height] = heights;
    for line in &p.above {
        c.spawn((
            Text::new(line),
            u.font(12.0),
            TextColor(if p.above_plain { DIM } else { DAMAGE }),
            Node {
                flex_shrink: 0.0,
                ..default()
            },
        ));
    }
    for (i, r) in p.list.iter().enumerate() {
        let mut e = c.spawn((
            Node {
                height: u.v(height),
                min_height: u.v(least),
                flex_shrink: if least < height { 1.0 } else { 0.0 },
                align_items: AlignItems::Center,
                column_gap: u.v(8.0),
                padding: UiRect::horizontal(u.v(9.0)),
                border: u.all(2.0),
                border_radius: u.round(4.0),
                ..default()
            },
            BackgroundColor(if r.open { CHOSEN } else { CARD }),
            BorderColor::all(if r.open { GOLD } else { Color::NONE }),
        ));
        e.with_children(|l| {
            l.spawn(Node {
                flex_direction: FlexDirection::Column,
                flex_grow: 1.0,
                flex_basis: px(0),
                min_width: px(0),
                overflow: Overflow::clip(),
                row_gap: u.v(if height < 60.0 { 1.0 } else { 4.0 }),
                ..default()
            })
            .with_children(|l| {
                l.spawn((
                    Text::new(&r.name),
                    u.head(16.0),
                    TextColor(Color::WHITE),
                    TextLayout::no_wrap(),
                ));
                l.spawn((
                    Text::new(&r.now),
                    u.font(NOW_FONT),
                    TextColor(DIM),
                    TextLayout::no_wrap(),
                ));
            });
            if let Some(c) = r.swatch {
                l.spawn((
                    Node {
                        width: u.v(26.0),
                        height: u.v(26.0),
                        border: u.all(1.0),
                        border_radius: u.round(3.0),
                        ..default()
                    },
                    BackgroundColor(rgb(c)),
                    BorderColor::all(LINE),
                ));
            }
            if r.damaged {
                l.spawn((
                    Node {
                        width: u.v(12.0),
                        height: u.v(12.0),
                        border_radius: u.round(6.0),
                        ..default()
                    },
                    BackgroundColor(DAMAGE),
                ));
            }
            l.spawn((
                Text::new("›"),
                u.font(18.0),
                TextColor(if r.open { GOLD } else { DIM }),
            ));
        });
        presses(&mut e, u, Target::Row(i));
    }
}

/// The list's last buttons.
fn feet(c: &mut ChildSpawnerCommands, u: Px, p: &PageView) {
    let ride = p.go_ride.then(|| ButtonView {
        target: Target::GoRide,
        label: "Go Ride!".into(),
        look: Look::Gold,
    });
    if p.extra.is_none() && ride.is_none() {
        return;
    }
    // (Two share the list's width.)
    let font = if p.extra.is_some() { 13.5 } else { face(44.0) };
    c.spawn(Node {
        column_gap: u.v(6.0),
        flex_shrink: 0.0,
        ..default()
    })
    .with_children(|c| {
        for b in p.extra.iter().chain(&ride) {
            wide_button(c, u, b, 44.0, font);
        }
    });
}

fn title(c: &mut ChildSpawnerCommands, u: Px, text: &str) {
    c.spawn((
        Text::new(text.to_uppercase()),
        u.head(12.5),
        TextColor(DIM),
        TextLayout::no_wrap(),
    ));
}

/// How far down the page is, and whether the sign has its line.
#[derive(Clone, Copy)]
struct Scroll {
    at: f32,
    sign: bool,
}

/// What scrolls, and under it the sign that it goes on below.
fn scrolling(
    c: &mut ChildSpawnerCommands,
    u: Px,
    scroll: Scroll,
    body: impl FnOnce(&mut ChildSpawnerCommands),
) {
    c.spawn(Node {
        flex_direction: FlexDirection::Column,
        flex_grow: 1.0,
        flex_basis: px(0),
        min_height: px(0),
        ..default()
    })
    .with_children(|c| {
        c.spawn((
            Node {
                flex_direction: FlexDirection::Column,
                flex_grow: 1.0,
                flex_basis: px(0),
                min_width: px(0),
                min_height: px(0),
                row_gap: u.v(5.0),
                overflow: Overflow::scroll_y(),
                // (The marker's ring is round what it is on: room for it.)
                margin: UiRect::new(u.v(-RING_W), u.v(-RING_W), u.v(-RING_W), px(0)),
                padding: u.all(RING_W),
                ..default()
            },
            ScrollPosition(Vec2::new(0.0, scroll.at)),
            Scrolled,
        ))
        .with_children(body);
        c.spawn((
            Node {
                display: sign_display(scroll.sign),
                height: u.v(SIGN),
                flex_shrink: 0.0,
                align_items: AlignItems::End,
                justify_content: JustifyContent::Center,
                ..default()
            },
            Visibility::Hidden,
            GoesOn,
            children![(
                Text::new("↓ more below"),
                u.font(12.0),
                TextColor(GOLD),
                TextLayout::no_wrap()
            )],
        ));
    });
}

/// The page under its title, and the box pinned to the bottom.
fn page_body<P: Bundle>(
    c: &mut ChildSpawnerCommands,
    u: Px,
    p: &PageView,
    at: Scroll,
    fit: Fit,
    pic: &mut impl FnMut(&ThumbKey) -> P,
) {
    scrolling(c, u, at, |c| {
        for b in &p.blocks {
            block(c, u, b, fit, pic);
        }
    });
    if let Some(b) = &p.buy {
        the_box(c, u, b);
    }
}

fn the_box(c: &mut ChildSpawnerCommands, u: Px, b: &BoxView) {
    c.spawn((
        Node {
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
            padding: u.all(8.0),
            row_gap: u.v(3.0),
            border: u.all(1.0),
            border_radius: u.round(6.0),
            ..default()
        },
        BackgroundColor(DARK),
        BorderColor::all(LINE),
    ))
    .with_children(|c| {
        // The name and what is different share a line where they fit.
        c.spawn(Node {
            flex_wrap: FlexWrap::Wrap,
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            column_gap: u.v(10.0),
            ..default()
        })
        .with_children(|c| {
            if !b.name.is_empty() {
                c.spawn((Text::new(&b.name), u.head(15.0), TextColor(Color::WHITE)));
            }
            if !b.compare.is_empty() {
                c.spawn((
                    Text::new(&b.compare),
                    u.font(12.0),
                    TextColor(Color::srgb(0.6, 0.9, 0.65)),
                ));
            }
        });
        if let Some(p) = &b.place {
            c.spawn((Text::new(p), u.font(12.0), TextColor(Color::WHITE)));
        }
        if let Some(r) = &b.refused {
            c.spawn((Text::new(r), u.font(12.0), TextColor(HEARTS)));
        }
        if let Some(n) = &b.note {
            c.spawn((Text::new(n), u.font(11.0), TextColor(DIM)));
        }
        let line = |c: &mut ChildSpawnerCommands, l: &[ButtonView], height: f32| {
            c.spawn(Node {
                column_gap: u.v(6.0),
                flex_shrink: 0.0,
                ..default()
            })
            .with_children(|c| {
                l.iter()
                    .for_each(|b| wide_button(c, u, b, height, face(height)))
            });
        };
        if b.keys {
            for keys in NumberKey::ROWS {
                let l: Vec<ButtonView> = keys
                    .iter()
                    .map(|k| ButtonView {
                        target: Target::Key(*k),
                        label: k.label(),
                        look: if *k == NumberKey::Ok {
                            Look::Gold
                        } else {
                            Look::Plain
                        },
                    })
                    .collect();
                line(c, &l, 40.0);
            }
        }
        if !b.buttons.is_empty() {
            line(c, &b.buttons, 44.0);
        }
    });
}

fn block<P: Bundle>(
    c: &mut ChildSpawnerCommands,
    u: Px,
    b: &BlockView,
    fit: Fit,
    pic: &mut impl FnMut(&ThumbKey) -> P,
) {
    let mut cards = |c: &mut ChildSpawnerCommands, group: usize, cards: &[CardView]| {
        if cards.is_empty() {
            return;
        }
        c.spawn(Node {
            display: Display::Grid,
            grid_template_columns: RepeatedGridTrack::flex(4, 1.0),
            column_gap: u.v(GAP),
            row_gap: u.v(GAP),
            ..default()
        })
        .with_children(|l| {
            for card in cards {
                picture(l, u, group, card, fit.picture, pic(&card.thumb));
            }
        });
    };
    c.spawn(Node {
        flex_direction: FlexDirection::Column,
        flex_shrink: 0.0,
        row_gap: u.v(4.0),
        ..default()
    })
    .with_children(|c| match b {
        BlockView::Pictures {
            group,
            title: t,
            cards: all,
            sheet: (at, of),
        } => {
            c.spawn(Node {
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                ..default()
            })
            .with_children(|h| {
                title(h, u, t);
                if *of > 1 {
                    let tall = fit.sheet;
                    let sheet = |by| Target::Sheet { group: *group, by };
                    h.spawn(Node {
                        align_items: AlignItems::Center,
                        column_gap: u.v(8.0),
                        ..default()
                    })
                    .with_children(|h| {
                        button(h, u, "‹", tall, 15.0, sheet(-1));
                        h.spawn((
                            Text::new(format!("{at} / {of}")),
                            u.font(13.0),
                            TextColor(Color::WHITE),
                        ));
                        button(h, u, "›", tall, 15.0, sheet(1));
                    });
                }
            });
            cards(c, *group, all);
        }
        BlockView::Colours {
            group,
            title: t,
            fields,
            squares,
            items,
        } => {
            c.spawn(Node {
                justify_content: JustifyContent::SpaceBetween,
                ..default()
            })
            .with_children(|h| {
                title(h, u, t);
                if let [f] = &fields[..] {
                    h.spawn((Text::new(&f.name), u.font(12.5), TextColor(Color::WHITE)));
                }
            });
            if fields.len() > 1 {
                c.spawn(Node {
                    column_gap: u.v(4.0),
                    ..default()
                })
                .with_children(|l| {
                    for f in fields {
                        field(l, u, f, fit.field);
                    }
                });
            }
            c.spawn(Node {
                display: Display::Grid,
                grid_template_columns: RepeatedGridTrack::flex(7, 1.0),
                row_gap: u.v(6.0),
                ..default()
            })
            .with_children(|g| {
                for s in squares {
                    square(g, u, *group, s, fit.square);
                }
            });
            cards(c, *group, items);
        }
        BlockView::Value {
            group,
            title: t,
            value,
            part,
            opens,
        } => {
            let tall = fit.value;
            let step = |by| Target::Step { group: *group, by };
            let mut line = c.spawn((
                Node {
                    height: u.v(tall),
                    align_items: AlignItems::Center,
                    border_radius: u.round(4.0),
                    padding: UiRect::left(u.v(10.0)),
                    ..default()
                },
                BackgroundColor(CARD),
            ));
            // (The keys' marker is on the whole line: ← and → change it.)
            line.with_children(|l| {
                l.spawn((
                    Text::new(t),
                    u.font(13.0),
                    TextColor(Color::WHITE),
                    Node {
                        flex_grow: 1.0,
                        ..default()
                    },
                ));
                button(l, u, "−", tall, 16.0, step(-1));
                l.spawn((Node {
                    // (Room between the longest one and − / +.)
                    min_width: u.v(102.0),
                    height: percent(100),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    row_gap: u.v(4.0),
                    ..default()
                },))
                    .with_children(|v| {
                        v.spawn((
                            Text::new(value),
                            u.font(13.0),
                            TextColor(if *opens { GOLD } else { Color::WHITE }),
                            TextLayout::no_wrap(),
                        ));
                        if let Some(part) = part {
                            v.spawn((
                                Node {
                                    width: u.v(70.0),
                                    height: u.v(4.0),
                                    border_radius: u.round(2.0),
                                    ..default()
                                },
                                BackgroundColor(LINE),
                                children![(
                                    Node {
                                        width: percent(part * 100.0),
                                        height: percent(100),
                                        border_radius: u.round(2.0),
                                        ..default()
                                    },
                                    BackgroundColor(GOLD),
                                )],
                            ));
                        }
                    });
                button(l, u, "+", tall, 16.0, step(1));
            });
            presses(&mut line, u, Target::Value(*group));
        }
        BlockView::Buttons(l) => {
            for b in l {
                c.spawn(Node::default())
                    .with_children(|c| wide_button(c, u, b, fit.value, face(fit.value)));
            }
        }
        BlockView::Lines(l) => {
            for t in l {
                c.spawn((Text::new(t), u.font(LINES_FONT), TextColor(DIM)));
            }
        }
        BlockView::Fold { label, open } => {
            let mut e = c.spawn((
                Node {
                    height: u.v(fit.fold),
                    flex_shrink: 0.0,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    padding: UiRect::horizontal(u.v(10.0)),
                    border_radius: u.round(4.0),
                    ..default()
                },
                BackgroundColor(CARD),
                children![
                    (
                        Text::new(label),
                        u.font(MORE_FONT),
                        TextColor(Color::WHITE),
                        TextLayout::no_wrap()
                    ),
                    (
                        Text::new(if *open { "−" } else { "+" }),
                        u.font(16.0),
                        TextColor(DIM)
                    ),
                ],
            ));
            presses(&mut e, u, Target::More);
        }
    });
}

fn field(l: &mut ChildSpawnerCommands, u: Px, f: &FieldView, height: f32) {
    let mut e = l.spawn((
        Node {
            flex_grow: 1.0,
            flex_basis: px(0),
            min_width: px(0),
            height: u.v(height),
            align_items: AlignItems::Center,
            column_gap: u.v(7.0),
            padding: UiRect::horizontal(u.v(7.0)),
            border: u.all(2.0),
            border_radius: u.round(4.0),
            overflow: Overflow::clip(),
            ..default()
        },
        BackgroundColor(if f.on { CHOSEN } else { CARD }),
        BorderColor::all(if f.on { GOLD } else { LINE }),
        children![
            (
                Node {
                    width: u.v(19.0),
                    height: u.v(19.0),
                    border_radius: u.round(3.0),
                    flex_shrink: 0.0,
                    ..default()
                },
                BackgroundColor(rgb(f.colour)),
            ),
            (
                Text::new(&f.name),
                u.head(12.5),
                TextColor(Color::WHITE),
                TextLayout::no_wrap(),
            )
        ],
    ));
    presses(&mut e, u, Target::Field(f.group));
}

/// The fitted mark is a shape as well as a colour. It is an overlay,
/// so equipping an item cannot make a row taller or move the next one.
fn fitted(c: &mut ChildSpawnerCommands, u: Px) {
    c.spawn((
        Node {
            position_type: PositionType::Absolute,
            top: u.v(2.0),
            right: u.v(2.0),
            width: u.v(16.0),
            height: u.v(16.0),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            border_radius: u.round(8.0),
            ..default()
        },
        BackgroundColor(GOLD),
        Pickable::IGNORE,
    ))
    .with_children(|badge| {
        // A tick made of two strokes survives fonts without a check mark.
        for (x, y, length, angle) in [(2.4, 8.0, 6.0, 45.0), (5.0, 7.0, 9.0, -45.0)] {
            badge.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: u.v(x),
                    top: u.v(y),
                    width: u.v(length),
                    height: u.v(2.4),
                    border_radius: u.round(1.2),
                    ..default()
                },
                UiTransform::from_rotation(Rot2::degrees(angle)),
                BackgroundColor(DARK),
                Pickable::IGNORE,
            ));
        }
    });
}

fn square(g: &mut ChildSpawnerCommands, u: Px, group: usize, s: &SquareView, height: f32) {
    let mut e = g.spawn((
        Node {
            width: u.v(44.0),
            height: u.v(height),
            border: u.all(if s.on { 3.0 } else { 1.0 }),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            border_radius: u.round(4.0),
            ..default()
        },
        BackgroundColor(rgb(s.colour)),
        BorderColor::all(if s.on { GOLD } else { LINE }),
    ));
    if s.dash {
        let [r, g, b] = s.colour.channels().map(u32::from);
        let dark = r * 3 + g * 6 + b < 1200;
        e.with_children(|s| {
            s.spawn((
                Text::new("–"),
                u.font(20.0),
                TextColor(if dark { Color::WHITE } else { DARK }),
            ));
        });
    }
    if s.on {
        e.with_children(|c| fitted(c, u));
    }
    presses(&mut e, u, Target::Choice { group, at: s.at });
}

fn picture(
    l: &mut ChildSpawnerCommands,
    u: Px,
    group: usize,
    card: &CardView,
    high: f32,
    rendering: impl Bundle,
) {
    let on = card.tone == Tone::On;
    let trying = card.tone == Tone::Trying;
    let mut e = l.spawn((
        Node {
            min_width: px(0),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            padding: u.all(2.0),
            border: u.all(2.0),
            border_radius: u.round(5.0),
            ..default()
        },
        BackgroundColor(if on {
            CHOSEN
        } else if trying {
            FITTING_BG
        } else {
            CARD
        }),
        BorderColor::all(match card.tone {
            Tone::On => GOLD,
            Tone::Trying => FITTING,
            _ => LINE,
        }),
    ));
    e.with_children(|c| {
        c.spawn((
            Node {
                width: u.v(high * THUMB_ASPECT),
                height: u.v(high * THUMB_ASPECT / card.thumb.card_aspect()),
                border_radius: u.round(3.0),
                ..default()
            },
            rendering,
        ));
        c.spawn((
            Text::new(&card.name),
            u.head(12.5),
            TextColor(if on { GOLD } else { Color::WHITE }),
            TextLayout::justify(Justify::Center),
        ));
        if !card.word.is_empty() {
            c.spawn((
                Text::new(&card.word),
                u.font(if on || trying { 11.0 } else { WORD_FONT }),
                TextColor(match card.tone {
                    Tone::On => GOLD,
                    Tone::Trying => FITTING,
                    Tone::Plain => DIM,
                    Tone::Price => HEARTS,
                    Tone::Short => HEARTS.with_alpha(0.55),
                }),
                TextLayout::no_wrap(),
            ));
        }
        if on {
            fitted(c, u);
        }
    });
    presses(&mut e, u, Target::Choice { group, at: card.at });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hair's 29 styles: four sheets on a phone, as drawn in the plan.
    #[test]
    fn sheets_hold_whole_lines() {
        assert_eq!(per_sheet(true, true), 8);
        assert_eq!(per_sheet(true, false), 4);
        assert_eq!(per_sheet(false, false), 8);
        assert_eq!(per_sheet(false, true), 16);
    }

    /// The sign at the lower edge is there while something is out of sight,
    /// and gone at the page's end.
    #[test]
    fn a_page_says_that_it_goes_on() {
        assert!(hidden_below(500.0, 449.0, 0.0));
        assert!(hidden_below(500.0, 449.0, 30.0));
        assert!(!hidden_below(500.0, 449.0, 51.0));
        assert!(!hidden_below(400.0, 449.0, 0.0));
        assert!(crate::font::covers("↓ more below … √ on now"));
    }

    /// The panel drawn and laid out with the real font in a window of
    /// `size` px, the UI scaled by `k`, with the real pointer system.
    fn panel_app(size: Vec2, k: f32) -> App {
        let physical = size.as_uvec2();
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::window::WindowPlugin {
                primary_window: Some(Window {
                    resolution: bevy::window::WindowResolution::new(physical.x, physical.y)
                        .with_scale_factor_override(1.0),
                    ..default()
                }),
                ..default()
            },
            bevy::input::InputPlugin,
            bevy::transform::TransformPlugin,
            bevy::image::ImagePlugin::default(),
            bevy::picking::DefaultPickingPlugins,
            bevy::text::TextPlugin,
            bevy::ui::UiPlugin,
            crate::font::UiFontPlugin,
            super::super::workshop::WorkshopCorePlugin,
            WorkshopPagePlugin,
        ))
        .init_asset::<TextureAtlasLayout>()
        .init_resource::<Thumbnails>()
        .insert_resource(UiScale(k))
        .add_systems(Startup, move |mut c: Commands| {
            // What the renderer would work out from the window.
            let mut camera = Camera::default();
            camera.computed.target_info = Some(bevy::camera::RenderTargetInfo {
                physical_size: physical,
                scale_factor: 1.0,
            });
            c.spawn((Camera2d, camera, GlobalTransform::default()));
        });
        app.finish();
        app
    }

    fn frames(app: &mut App, n: usize) {
        for _ in 0..n {
            app.update();
        }
    }

    fn show(app: &mut App, p: &PageView) {
        let mut v = app.world_mut().resource_mut::<WorkshopView>();
        v.open = true;
        v.page = Some(p.clone());
        frames(app, 4);
    }

    /// Where the targets are (window px).
    fn placed(app: &mut App) -> Vec<(Target, Rect)> {
        let mut q = (app.world_mut()).query::<(&Pressed, &ComputedNode, &UiGlobalTransform)>();
        q.iter(app.world())
            .map(|(p, n, t)| (p.0, Rect::from_center_size(t.translation, n.size())))
            .collect()
    }

    fn at(app: &mut App, t: Target) -> Rect {
        let all = placed(app);
        let found = all.iter().find(|(x, _)| *x == t);
        found.unwrap_or_else(|| panic!("no {t:?}: {all:?}")).1
    }

    fn touch(app: &mut App, phase: TouchPhase, position: Vec2) {
        let mut q = app
            .world_mut()
            .query_filtered::<Entity, With<PrimaryWindow>>();
        let window = q.single(app.world()).unwrap();
        app.world_mut().write_message(TouchInput {
            phase,
            position,
            window,
            force: None,
            id: 1,
        });
        app.update();
    }

    /// What the panel reported since the last call.
    fn pressed(app: &mut App) -> Vec<WorkshopPointerEvent> {
        std::mem::take(&mut app.world_mut().resource_mut::<WorkshopPointer>().0)
    }

    fn tap(app: &mut App, p: Vec2) -> Vec<WorkshopPointerEvent> {
        touch(app, TouchPhase::Started, p);
        touch(app, TouchPhase::Ended, p);
        pressed(app)
    }

    fn row(name: &str) -> ListRowView {
        ListRowView {
            name: name.into(),
            now: "on now".into(),
            swatch: None,
            open: false,
            damaged: false,
        }
    }

    fn value(group: usize, title: &str, value: &str) -> BlockView {
        BlockView::Value {
            group,
            title: title.into(),
            value: value.into(),
            part: None,
            opens: true,
        }
    }

    /// A page longer than its window, with a box.
    fn long_page() -> PageView {
        let names = ["Bike", "Clothes", "Rider"].map(String::from).to_vec();
        PageView {
            tabs: (names, 1),
            list: ["Helmet", "Glasses", "Jersey"].map(row).to_vec(),
            back: true,
            title: Some("Jersey".into()),
            hearts: "1,000 ♥".into(),
            blocks: (0..24)
                .map(|i| value(i, &format!("Value {i}"), "0"))
                .collect(),
            buy: Some(BoxView {
                name: "Aero jersey".into(),
                compare: "3 s faster on the flat, 10 g lighter".into(),
                buttons: vec![ButtonView {
                    target: Target::Buy,
                    label: "Buy and wear · 200 ♥".into(),
                    look: Look::Gold,
                }],
                ..default()
            }),
            ..default()
        }
    }

    const SIZES: [(Vec2, f32); 10] = [
        (Vec2::new(568.0, 320.0), 0.75),
        (Vec2::new(320.0, 568.0), 0.75),
        (Vec2::new(900.0, 880.0), 1.0),
        (Vec2::new(1024.0, 768.0), 0.9),
        (Vec2::new(850.0, 1334.0), 1.0),
        (Vec2::new(1280.0, 720.0), 1.0),
        (Vec2::new(1920.0, 1080.0), 1.0),
        (Vec2::new(390.0, 844.0), 0.75),
        (Vec2::new(375.0, 667.0), 0.75),
        (Vec2::new(844.0, 390.0), 0.75),
    ];

    #[test]
    fn the_mirror_and_the_pointer_agree_in_square_windows() {
        for size in [
            Vec2::new(568.0, 320.0),
            Vec2::new(900.0, 880.0),
            Vec2::new(1024.0, 768.0),
        ] {
            let width = side_share(size).unwrap();
            assert!(width <= 0.6);
            let edge = Vec2::new(width * size.x, size.y * 0.5);
            for page in [true, false] {
                assert!(on_panel(size, edge - Vec2::X, page));
                assert!(!on_panel(size, edge + Vec2::X, page));
            }
        }
        assert!(!on_phone(Vec2::new(1440.0, 900.0)));
        assert!(panel_scale(Vec2::new(850.0, 1334.0)) > 1.5);
    }

    #[test]
    fn only_a_stationary_choice_previews_and_only_once() {
        let mut st = PagePointer::default();
        let card = |at| Some(Target::Choice { group: 2, at });
        assert_eq!(st.moved_to(card(1), 0.0), None);
        assert_eq!(st.moved_to(card(2), 0.1), None);
        assert_eq!(st.rested(0.16), None);
        assert_eq!(st.moved_to(card(2), 0.20), None);
        assert_eq!(
            st.rested(0.25),
            Some(WorkshopPointerEvent::PageHover(card(2)))
        );
        assert_eq!(st.rested(1.0), None);
        assert_eq!(
            st.moved_to(None, 1.1),
            Some(WorkshopPointerEvent::PageHover(None))
        );
        st.moved_to(card(1), 1.2);
        st.cancel();
        assert_eq!(st.rested(2.0), None);
        st.moved_to(card(1), 2.1);
        st.take_focus();
        assert_eq!(st.rested(2.4), None);
        st.moved_to(card(1), 2.5);
        assert_eq!(
            st.rested(2.7),
            Some(WorkshopPointerEvent::PageHover(card(1)))
        );
    }

    #[test]
    fn a_mouse_click_during_the_next_preview_picks_the_card_under_the_pointer() {
        use bevy::time::TimeUpdateStrategy;
        let mut app = panel_app(Vec2::new(1440., 900.), 1.0);
        app.insert_resource(TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_millis(20),
        ));
        let mut page = long_page();
        page.blocks = vec![BlockView::Colours {
            group: 0,
            title: "Colour".into(),
            fields: vec![],
            squares: (0..3)
                .map(|at| SquareView {
                    at,
                    colour: Rgb(0x885522),
                    on: at == 0,
                    dash: false,
                })
                .collect(),
            items: vec![],
        }];
        show(&mut app, &page);
        let window = app
            .world_mut()
            .query_filtered::<Entity, With<PrimaryWindow>>()
            .single(app.world())
            .unwrap();
        let card = |at| Target::Choice { group: 0, at };
        let a = at(&mut app, card(1));
        let b = at(&mut app, card(2));
        let cursor = |app: &mut App, to: Vec2| {
            app.world_mut()
                .get_mut::<Window>(window)
                .unwrap()
                .set_cursor_position(Some(to));
            app.update();
        };
        cursor(&mut app, Vec2::ONE);
        pressed(&mut app);
        cursor(&mut app, a.center());
        frames(&mut app, 8);
        assert_eq!(
            pressed(&mut app),
            [WorkshopPointerEvent::PageHover(Some(card(1)))]
        );
        cursor(&mut app, (a.center() + b.center()) * 0.5);
        assert_eq!(pressed(&mut app), [WorkshopPointerEvent::PageHover(None)]);
        cursor(&mut app, b.center());
        frames(&mut app, 2);
        assert!(app.world().resource::<PagePointer>().preview_pending());
        for state in [ButtonState::Pressed, ButtonState::Released] {
            app.world_mut().write_message(MouseButtonInput {
                button: MouseButton::Left,
                state,
                window,
            });
            app.update();
        }
        frames(&mut app, 12);
        assert!(!app.world().resource::<PagePointer>().preview_pending());
        assert_eq!(pressed(&mut app), [WorkshopPointerEvent::Page(card(2))]);
        // Jump and click in the same frame, then return to the last
        // card. The ordinary mouse-move handler never saw the jump.
        for state in [ButtonState::Pressed, ButtonState::Released] {
            app.world_mut().write_message(MouseButtonInput {
                button: MouseButton::Left,
                state,
                window,
            });
        }
        cursor(&mut app, a.center());
        assert_eq!(pressed(&mut app), [WorkshopPointerEvent::Page(card(1))]);
        cursor(&mut app, b.center());
        frames(&mut app, 8);
        assert_eq!(
            pressed(&mut app),
            [WorkshopPointerEvent::PageHover(Some(card(2)))]
        );
    }

    #[test]
    fn switching_pages_cancels_even_the_same_target_under_the_finger() {
        for (size, k) in SIZES {
            let mut app = panel_app(size, k);
            let mut page = long_page();
            show(&mut app, &page);
            let p = at(&mut app, Target::Buy).center();
            touch(&mut app, TouchPhase::Started, p);
            page.title = Some("Glasses".into());
            show(&mut app, &page);
            touch(&mut app, TouchPhase::Ended, p);
            assert!(pressed(&mut app).is_empty());
            assert_eq!(tap(&mut app, p), [WorkshopPointerEvent::Page(Target::Buy)]);
        }
    }

    #[test]
    fn previews_leave_the_grid_and_scroll_position_in_place() {
        for (size, k) in SIZES {
            let mut app = panel_app(size, k);
            show(&mut app, &long_page());
            let first = at(&mut app, Target::Value(0));
            let buy = at(&mut app, Target::Buy);
            for label in [Some("Carbon 45  ·  Enter to try on"), None] {
                app.world_mut().resource_mut::<WorkshopView>().page_preview =
                    label.map(String::from);
                frames(&mut app, 4);
                assert_eq!(at(&mut app, Target::Value(0)), first);
                assert_eq!(at(&mut app, Target::Buy), buy);
                let mut strip = app
                    .world_mut()
                    .query_filtered::<&Node, With<PreviewStrip>>();
                let n = strip.single(app.world()).unwrap();
                assert_eq!(n.display == Display::Flex, label.is_some());
            }
        }
    }

    /// A tap presses what is under it, once, whatever the UI's scale; a
    /// finger never hovers.
    #[test]
    fn a_tap_presses_what_is_under_it_and_never_hovers() {
        for (size, k) in SIZES {
            let mut app = panel_app(size, k);
            show(&mut app, &long_page());
            pressed(&mut app);
            for t in [Target::Buy, Target::Step { group: 1, by: 1 }] {
                let p = at(&mut app, t).center();
                assert!(app.world().resource::<PagePointer>().hover.is_none());
                assert_eq!(
                    tap(&mut app, p),
                    [WorkshopPointerEvent::Page(t)],
                    "{size}: {t:?} at {p}"
                );
            }
        }
    }

    /// A drag over the page scrolls it and presses nothing, also where it
    /// ends; the scene behind does not get it. What is scrolled out of sight
    /// cannot be pressed through the box.
    #[test]
    fn a_drag_scrolls_the_page_and_presses_nothing() {
        for (size, k) in SIZES {
            let mut app = panel_app(size, k);
            show(&mut app, &long_page());
            pressed(&mut app);
            let t = Target::Value(1);
            let from = at(&mut app, t);
            touch(&mut app, TouchPhase::Started, from.center());
            assert!(app.world().resource::<PagePointer>().owns_input());
            for i in 1..=6 {
                touch(
                    &mut app,
                    TouchPhase::Moved,
                    from.center() - Vec2::Y * 10.0 * i as f32,
                );
                assert!(app.world().resource::<PagePointer>().owns_input());
            }
            touch(&mut app, TouchPhase::Ended, from.center() - Vec2::Y * 60.0);
            frames(&mut app, 3);
            assert_eq!(pressed(&mut app), [], "{size}");
            let moved = from.center().y - at(&mut app, t).center().y;
            // (Without the first steps, which could still be a tap.)
            assert!((47.0..=61.0).contains(&moved), "{size}: {moved}");
            assert!(!app.world().resource::<PagePointer>().owns_input());
            // Back at the top; the last value lies below the page's edge.
            touch(&mut app, TouchPhase::Started, from.center());
            touch(&mut app, TouchPhase::Moved, from.center() + Vec2::Y * 400.0);
            touch(&mut app, TouchPhase::Ended, from.center() + Vec2::Y * 400.0);
            frames(&mut app, 3);
            assert_eq!(at(&mut app, t), from, "{size}");
            let last = at(&mut app, Target::Value(23)).center();
            assert!(
                !tap(&mut app, last).contains(&WorkshopPointerEvent::Page(Target::Value(23))),
                "{size}"
            );
        }
    }

    /// Two presses on one spot are two presses of one button: a value that
    /// changes, the box that comes and goes, and the first digit on the keys
    /// move nothing under the pointer.
    #[test]
    fn a_second_press_on_the_same_spot_hits_the_same_button() {
        for (size, k) in SIZES {
            let mut app = panel_app(size, k);
            let mut p = long_page();
            show(&mut app, &p);
            let step = Target::Step { group: 1, by: 1 };
            let before = at(&mut app, step);
            p.blocks[1] = value(1, "Value 1", "a sash across the chest");
            show(&mut app, &p);
            assert_eq!(at(&mut app, step), before, "{size}");
            p.buy = None;
            show(&mut app, &p);
            assert_eq!(at(&mut app, step), before, "{size}: without the box");
            let keys = |name: &str| BoxView {
                name: name.into(),
                keys: true,
                ..default()
            };
            p.buy = Some(keys("No race number"));
            show(&mut app, &p);
            let all = placed(&mut app);
            let is_key = |t: &Target| matches!(t, Target::Key(_));
            let before: Vec<_> = all.into_iter().filter(|(t, _)| is_key(t)).collect();
            assert_eq!(before.len(), 13);
            p.buy = Some(keys("Race number 7"));
            show(&mut app, &p);
            for (t, r) in before {
                assert_eq!(at(&mut app, t), r, "{size} {t:?}");
            }
        }
    }

    /// The panel, its box and buttons are inside every window, no two
    /// things that can be pressed lie on each other, and a finger finds the
    /// buttons (a phone's 40 px).
    #[test]
    fn the_panel_fits_every_window() {
        for (size, k) in SIZES {
            let mut app = panel_app(size, k);
            show(&mut app, &long_page());
            let all = placed(&mut app);
            let window = Rect::from_corners(Vec2::ZERO, size);
            for t in [Target::Buy, Target::Back] {
                let r = at(&mut app, t);
                assert!(
                    window.contains(r.min) && window.contains(r.max),
                    "{size}: {t:?} {r:?}"
                );
                if on_phone(size) {
                    assert!(r.height() >= 39.5, "{size}: {t:?} {r:?}");
                }
            }
            for (i, (a, ra)) in all.iter().enumerate() {
                for (b, rb) in &all[i + 1..] {
                    let on = ra.intersect(*rb);
                    // (− and + stand on their own value, the smaller one
                    // counts; the page scrolls under the box.)
                    let same = matches!((a, b), (Target::Value(v), Target::Step { group, .. })
                        | (Target::Step { group, .. }, Target::Value(v)) if v == group);
                    let boxed = |t: &Target| matches!(t, Target::Buy | Target::Back);
                    assert!(
                        on.is_empty()
                            || on.width().min(on.height()) < 0.6
                            || same
                            || boxed(a)
                            || boxed(b),
                        "{size}: {a:?} {ra:?} on {b:?} {rb:?}"
                    );
                }
            }
        }
    }

    /// Regression: "No answer from your account …" over the list pushed
    /// *Go Ride!* out of the panel.
    #[test]
    fn a_long_line_over_the_list_leaves_the_buttons_in_the_panel() {
        for (size, k) in SIZES {
            let mut app = panel_app(size, k);
            let foot = |target, label: &str| ButtonView {
                target,
                label: label.into(),
                look: Look::Gold,
            };
            let mut p = PageView {
                list: (0..7).map(|i| row(&format!("Row {i}"))).collect(),
                title: None,
                blocks: vec![],
                buy: None,
                go_ride: true,
                extra: Some(foot(Target::OnBike, "On the bike")),
                ..long_page()
            };
            show(&mut app, &p);
            let ride = at(&mut app, Target::GoRide);
            let first = at(&mut app, Target::Row(0));
            p.above = vec![
                "No answer from your account. Check your garage when you reconnect. \
                 Retrying here in the same session uses the original request."
                    .into(),
            ];
            show(&mut app, &p);
            assert_eq!(at(&mut app, Target::GoRide), ride, "{size}");
            let row = at(&mut app, Target::Row(0));
            assert!(row.min.y > first.min.y + 20.0, "{size}: under the line");
            if !on_phone(size) {
                let last = at(&mut app, Target::Row(6));
                assert!(last.max.y < ride.min.y, "{size}: {last:?} {ride:?}");
                assert!(last.height() >= 40.0, "{size}: {last:?}");
            }
        }
    }

    /// The marker's place is scrolled into sight; another page starts at its
    /// top again.
    #[test]
    fn the_marker_is_scrolled_into_sight() {
        for (size, k) in SIZES {
            let mut app = panel_app(size, k);
            let mut p = long_page();
            show(&mut app, &p);
            let edge = at(&mut app, Target::Buy).min.y;
            assert!(at(&mut app, Target::Value(23)).min.y > edge, "{size}");
            app.world_mut().resource_mut::<WorkshopView>().page_focus =
                Some((Target::Value(23), true));
            frames(&mut app, 4);
            let r = at(&mut app, Target::Value(23));
            assert!(r.max.y <= edge + 1.0, "{size}: {r:?} {edge}");
            let first = at(&mut app, Target::Value(0));
            app.world_mut().resource_mut::<WorkshopView>().page_focus = None;
            p.title = Some("Socks".into());
            show(&mut app, &p);
            assert!(at(&mut app, Target::Value(0)).min.y > first.min.y, "{size}");
        }
    }

    /// The race number's keys come under the page (4T stage 3): whatever the
    /// page's length, the row that is typed in stays whole above them and
    /// above "more below".
    #[test]
    fn the_marked_row_stays_whole_when_the_box_comes() {
        for (size, k) in SIZES {
            for n in 3..16 {
                let mut app = panel_app(size, k);
                let mut p = long_page();
                p.blocks.truncate(n);
                let keys = p.buy.take();
                show(&mut app, &p);
                p.buy = keys;
                let last = Target::Value(n - 1);
                app.world_mut().resource_mut::<WorkshopView>().page_focus = Some((last, true));
                show(&mut app, &p);
                frames(&mut app, 4);
                let r = at(&mut app, last);
                let mut q = (app.world_mut())
                    .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<Scrolled>>();
                let (node, t) = q.single(app.world()).expect("the page");
                let place = Rect::from_center_size(t.translation, node.size());
                assert!(
                    r.min.y >= place.min.y - 0.6 && r.max.y <= place.max.y + 0.6,
                    "{size}, {n} rows: {r:?} in {place:?}"
                );
            }
        }
    }

    /// A page of the menu over the panel: it does not show through and takes
    /// no tap, and is back afterwards.
    #[test]
    fn the_panel_hides_under_a_page_of_the_menu() {
        for (size, k) in SIZES {
            let mut app = panel_app(size, k);
            let p = long_page();
            show(&mut app, &p);
            let value = at(&mut app, Target::Value(0)).center();
            app.world_mut().resource_mut::<WorkshopView>().under_menu = true;
            frames(&mut app, 4);
            assert_eq!(placed(&mut app), [], "{size}");
            assert_eq!(tap(&mut app, value), [], "{size}");
            app.world_mut().resource_mut::<WorkshopView>().under_menu = false;
            frames(&mut app, 4);
            assert_eq!(at(&mut app, Target::Value(0)).center(), value, "{size}");
        }
    }

    /// The room's ‹ Back (no panel is open) is pressed the same way: the
    /// UI's own clicks did not reach it in the browser (2026-12-29).
    #[test]
    fn the_rooms_back_button_is_pressed_like_the_panels() {
        for (size, k) in SIZES {
            let mut app = panel_app(size, k);
            let mut v = app.world_mut().resource_mut::<WorkshopView>();
            v.open = true;
            v.back = true;
            app.world_mut().spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(20),
                    top: px(60),
                    width: px(96),
                    height: px(56),
                    ..default()
                },
                Pressed(Target::Back),
            ));
            frames(&mut app, 4);
            let middle = at(&mut app, Target::Back).center();
            assert_eq!(tap(&mut app, middle), [WorkshopPointerEvent::Back]);
            let beside = middle + Vec2::new(0.0, 100.0);
            assert_eq!(tap(&mut app, beside), []);
            // Where no way back shows, nothing is there.
            app.world_mut().resource_mut::<WorkshopView>().back = false;
            frames(&mut app, 2);
            assert_eq!(tap(&mut app, middle), []);
        }
    }
}
