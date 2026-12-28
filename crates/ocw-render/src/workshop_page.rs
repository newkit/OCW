//! A page of the simple workshop, drawn for the trial pictures (spec 14
//! Phase 4, 4T stage 1): the panel at the left of a wide window with the
//! tab's list beside the page, or under the rider on an upright phone.
//! Reachable only by the developer command `workshop.trial`; nothing here
//! answers a press yet. Stage 2 makes the real pages.

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use ocw_core::Rgb;

use crate::font::heading;
use crate::thumbs::{ThumbKey, Thumbnails};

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
    pub thumb: ThumbKey,
    pub name: String,
    pub word: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BlockView {
    /// Pictures, four in a line; more than one sheet has ‹ n / m ›.
    Pictures {
        title: String,
        cards: Vec<CardView>,
        /// The sheet shown (from 1) and how many there are.
        sheet: (usize, usize),
    },
    /// Colour squares, seven in a line. Several colours share one grid: a
    /// button each, with its colour and its name.
    Colours {
        title: String,
        /// (label, colour, chosen); one: only its name beside the title.
        fields: Vec<(String, Rgb, bool)>,
        /// (colour, chosen, "none" or "as it comes": marked with a dash, as
        /// it shows the same colour as another square).
        squares: Vec<(Rgb, bool, bool)>,
    },
    /// A value with − and +.
    Value { title: String, value: String },
}

/// The box at the panel's bottom while something is tried on.
#[derive(Debug, Clone, PartialEq)]
pub struct BuyView {
    pub name: String,
    /// "Now on: Road - climbing": the other bike that gives it up.
    pub place: Option<String>,
    pub compare: String,
    /// "No effect in Profile and Equal races".
    pub note: Option<String>,
    pub button: String,
    /// It can be pressed.
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListRowView {
    pub name: String,
    pub now: String,
    pub swatch: Option<Rgb>,
    pub open: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageView {
    /// The tabs' names and the open one.
    pub tabs: (Vec<String>, usize),
    pub list: Vec<ListRowView>,
    pub title: String,
    pub hearts: String,
    pub blocks: Vec<BlockView>,
    /// The page's last line ("More: third colour, cut").
    pub more: Option<String>,
    pub buy: Option<BuyView>,
    /// How far the page is scrolled (logical px).
    pub scroll: f32,
}

/// The page shown now (`None`: today's workshop).
#[derive(Resource, Default, Debug, Clone, PartialEq)]
pub struct TrialPage(pub Option<PageView>);

/// An upright window has the panel under the rider, from this part of the
/// height on.
pub const UPRIGHT_TOP: f32 = 0.38;
/// The panel's right edge on a wide window (logical px at 720 px height).
pub const WIDE_RIGHT: f32 = 643.0;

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

const PANEL: Color = Color::srgb(0.108, 0.113, 0.128);
const CARD: Color = Color::srgb(0.165, 0.17, 0.19);
const DARK: Color = Color::srgb(0.06, 0.063, 0.075);
const CHOSEN: Color = Color::srgb(0.355, 0.29, 0.11);
const GOLD: Color = Color::srgb(0.97, 0.765, 0.26);
const LINE: Color = Color::srgb(0.27, 0.28, 0.31);
const DIM: Color = Color::srgb(0.72, 0.73, 0.76);
const HEARTS: Color = Color::srgb(1.0, 0.5, 0.6);

#[derive(Component)]
struct TrialRoot;
#[derive(Component)]
struct FrontLight;
/// The part of the page that scrolls.
#[derive(Component)]
struct Scrolled;
/// The sign at its lower edge that it goes on below.
#[derive(Component)]
struct GoesOn;

pub struct WorkshopPagePlugin;

impl Plugin for WorkshopPagePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TrialPage>()
            .add_systems(
                Update,
                (
                    (draw_page, front_light).after(super::workshop::WorkshopDrawSet),
                    log_room,
                ),
            )
            // After the layout, so the sign is there with the page.
            .add_systems(PostUpdate, goes_on.after(bevy::ui::UiSystems::PostLayout));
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
    page: Res<TrialPage>,
    view: Res<super::workshop::WorkshopView>,
    mut light: Query<(Entity, &mut Transform, &mut PointLight), With<FrontLight>>,
) {
    // As bright on the rider from near as from afar.
    let power = 9_000.0 * view.eye.distance_squared(view.target);
    let at = Transform::from_translation(view.eye + Vec3::Y * 0.5);
    match (light.single_mut(), page.0.is_some()) {
        (Ok((e, ..)), false) => commands.entity(e).despawn(),
        (Ok((_, mut t, mut l)), true) => {
            *t = at;
            l.intensity = power;
        }
        (Err(_), true) => {
            commands.spawn((
                PointLight {
                    intensity: power,
                    range: 5.0,
                    color: Color::srgb(1.0, 0.96, 0.9),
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

/// How much of the page is out of sight, once per layout – the trial's
/// question in numbers.
fn log_room(
    q: Query<(&ComputedNode, &Scrolled)>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut last: Local<Vec2>,
) {
    let Ok((n, _)) = q.single() else { return };
    let k = windows.single().map_or(1.0, Window::scale_factor);
    let now = Vec2::new(n.content_size().y, n.size().y) / k;
    if now.y > 0.0 && *last != now {
        *last = now;
        info!(
            "workshop trial: the page needs {:.0} px of {:.0} px: {}",
            now.x,
            now.y,
            if now.x > now.y + 0.5 {
                "scrolls"
            } else {
                "fits"
            }
        );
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

/// The sign shows while there is more below.
fn goes_on(
    page: Query<(&ComputedNode, &ScrollPosition), With<Scrolled>>,
    mut sign: Query<&mut Visibility, With<GoesOn>>,
) {
    let (Ok((n, at)), Ok(mut v)) = (page.single(), sign.single_mut()) else {
        return;
    };
    let at = at.y / n.inverse_scale_factor();
    v.set_if_neq(if hidden_below(n.content_size().y, n.size().y, at) {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    });
}

#[allow(clippy::too_many_arguments)]
fn draw_page(
    mut commands: Commands,
    page: Res<TrialPage>,
    old: Query<Entity, With<TrialRoot>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    ui_scale: Option<Res<UiScale>>,
    mut thumbs: ResMut<Thumbnails>,
    mut images: ResMut<Assets<Image>>,
    mut last: Local<Option<(PageView, Vec2, f32)>>,
) {
    let Some(p) = &page.0 else {
        if last.take().is_some() {
            old.iter().for_each(|e| commands.entity(e).despawn());
        }
        return;
    };
    let size = windows.single().map_or(Vec2::new(1280.0, 720.0), |w| {
        Vec2::new(w.width(), w.height())
    });
    let k = ui_scale.map_or(1.0, |s| s.0);
    let now = (p.clone(), size, k);
    if last.as_ref() == Some(&now) {
        return;
    }
    *last = Some(now);
    old.iter().for_each(|e| commands.entity(e).despawn());
    let upright = size.y > size.x;
    let u = Px(if upright { k } else { k / (size.y / 720.0) });
    let mut pic = |t: &ThumbKey| thumbs.image(t, &mut images);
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
            TrialRoot,
        ))
        .id();
    let mut root = commands.entity(root);
    if upright {
        root.with_children(|r| {
            hearts_chip(r, u, &p.hearts);
            r.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0),
                    right: px(0),
                    top: percent(UPRIGHT_TOP * 100.0),
                    bottom: px(0),
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::axes(u.v(PAGE_SIDE[1]), u.v(6.0)),
                    border: UiRect::top(u.v(1.0)),
                    border_radius: BorderRadius::top(u.v(14.0)),
                    row_gap: u.v(4.0),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(LINE),
            ))
            .with_children(|c| {
                c.spawn(Node {
                    align_items: AlignItems::Center,
                    column_gap: u.v(12.0),
                    flex_shrink: 0.0,
                    ..default()
                })
                .with_children(|h| {
                    button(h, u, &format!("‹ {}", p.tabs.0[p.tabs.1]), 40.0, 15.0);
                    h.spawn((Text::new(&p.title), u.head(22.0), TextColor(Color::WHITE)));
                });
                page_body(c, u, p, true, &mut pic);
            });
        });
    } else {
        root.with_children(|r| {
            r.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: u.v(16.0),
                    top: u.v(16.0),
                    bottom: u.v(16.0),
                    width: u.v(WIDE_RIGHT - 16.0),
                    border: u.all(1.0),
                    border_radius: u.round(8.0),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(LINE),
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
                    BorderColor::all(LINE),
                ))
                .with_children(|c| list(c, u, p));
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
                        Text::new(&p.title),
                        u.head(23.0),
                        TextColor(Color::WHITE),
                        Node {
                            flex_shrink: 0.0,
                            ..default()
                        },
                    ));
                    page_body(c, u, p, false, &mut pic);
                });
            });
        });
    }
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
        children![(Text::new(hearts), u.font(16.0), TextColor(HEARTS))],
    ));
}

fn button(c: &mut ChildSpawnerCommands, u: Px, text: &str, height: f32, font: f32) {
    c.spawn((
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
}

/// The narrow list: Back, the hearts, the tabs and the rows.
fn list(c: &mut ChildSpawnerCommands, u: Px, p: &PageView) {
    c.spawn(Node {
        justify_content: JustifyContent::SpaceBetween,
        align_items: AlignItems::Center,
        flex_shrink: 0.0,
        ..default()
    })
    .with_children(|h| {
        button(h, u, "‹ Back", 34.0, 14.0);
        h.spawn((Text::new(&p.hearts), u.font(16.0), TextColor(HEARTS)));
    });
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
            t.spawn((
                Node {
                    flex_grow: 1.0,
                    height: u.v(36.0),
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
        }
    });
    for r in &p.list {
        c.spawn((
            Node {
                height: u.v(64.0),
                flex_shrink: 0.0,
                align_items: AlignItems::Center,
                column_gap: u.v(8.0),
                padding: UiRect::horizontal(u.v(9.0)),
                border: u.all(2.0),
                border_radius: u.round(4.0),
                ..default()
            },
            BackgroundColor(if r.open { CHOSEN } else { CARD }),
            BorderColor::all(if r.open { GOLD } else { Color::NONE }),
        ))
        .with_children(|l| {
            l.spawn(Node {
                flex_direction: FlexDirection::Column,
                flex_grow: 1.0,
                flex_basis: px(0),
                min_width: px(0),
                overflow: Overflow::clip(),
                row_gap: u.v(4.0),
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
            l.spawn((
                Text::new("›"),
                u.font(18.0),
                TextColor(if r.open { GOLD } else { DIM }),
            ));
        });
    }
    c.spawn(Node {
        flex_grow: 1.0,
        ..default()
    });
    button(c, u, "Go Ride!", 44.0, 18.0);
}

fn title(c: &mut ChildSpawnerCommands, u: Px, text: &str) {
    c.spawn((
        Text::new(text.to_uppercase()),
        u.head(12.5),
        TextColor(DIM),
        TextLayout::no_wrap(),
    ));
}

/// The page under its title, and the buy box pinned to the bottom.
fn page_body(
    c: &mut ChildSpawnerCommands,
    u: Px,
    p: &PageView,
    upright: bool,
    pic: &mut impl FnMut(&ThumbKey) -> Handle<Image>,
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
                ..default()
            },
            ScrollPosition(Vec2::new(0.0, p.scroll / u.0)),
            Scrolled,
        ))
        .with_children(|c| {
            for b in &p.blocks {
                block(c, u, b, upright, pic);
            }
            if let Some(m) = &p.more {
                c.spawn((
                    Node {
                        height: u.v(if upright { 44.0 } else { 36.0 }),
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
                            Text::new(m),
                            u.font(MORE_FONT),
                            TextColor(Color::WHITE),
                            TextLayout::no_wrap()
                        ),
                        (Text::new("›"), u.font(16.0), TextColor(DIM)),
                    ],
                ));
            }
        });
        c.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(0),
                bottom: px(0),
                height: u.v(24.0),
                align_items: AlignItems::End,
                justify_content: JustifyContent::Center,
                ..default()
            },
            BackgroundGradient::from(LinearGradient::to_top(vec![
                ColorStop::percent(PANEL, 60.0),
                ColorStop::percent(PANEL.with_alpha(0.0), 100.0),
            ])),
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
    if let Some(b) = &p.buy {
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
                c.spawn((Text::new(&b.name), u.head(15.0), TextColor(Color::WHITE)));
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
            if let Some(n) = &b.note {
                c.spawn((Text::new(n), u.font(11.0), TextColor(DIM)));
            }
            c.spawn((
                Node {
                    height: u.v(44.0),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    border_radius: u.round(6.0),
                    ..default()
                },
                BackgroundColor(if b.enabled { GOLD } else { LINE }),
                children![(
                    Text::new(&b.button),
                    u.font(16.0),
                    TextColor(if b.enabled { DARK } else { DIM })
                )],
            ));
        });
    }
}

fn block(
    c: &mut ChildSpawnerCommands,
    u: Px,
    b: &BlockView,
    upright: bool,
    pic: &mut impl FnMut(&ThumbKey) -> Handle<Image>,
) {
    c.spawn(Node {
        flex_direction: FlexDirection::Column,
        flex_shrink: 0.0,
        row_gap: u.v(4.0),
        ..default()
    })
    .with_children(|c| match b {
        BlockView::Pictures {
            title: t,
            cards,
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
                    let tall = if upright { 44.0 } else { 26.0 };
                    h.spawn(Node {
                        align_items: AlignItems::Center,
                        column_gap: u.v(8.0),
                        ..default()
                    })
                    .with_children(|h| {
                        button(h, u, "‹", tall, 15.0);
                        h.spawn((
                            Text::new(format!("{at} / {of}")),
                            u.font(13.0),
                            TextColor(Color::WHITE),
                        ));
                        button(h, u, "›", tall, 15.0);
                    });
                }
            });
            c.spawn(Node {
                display: Display::Grid,
                grid_template_columns: RepeatedGridTrack::flex(4, 1.0),
                column_gap: u.v(GAP),
                row_gap: u.v(GAP),
                ..default()
            })
            .with_children(|l| {
                for card in cards {
                    picture(l, u, card, upright, pic(&card.thumb));
                }
            });
        }
        BlockView::Colours {
            title: t,
            fields,
            squares,
        } => {
            c.spawn(Node {
                justify_content: JustifyContent::SpaceBetween,
                ..default()
            })
            .with_children(|h| {
                title(h, u, t);
                if let [(name, _, _)] = &fields[..] {
                    h.spawn((Text::new(name), u.font(12.5), TextColor(Color::WHITE)));
                }
            });
            if fields.len() > 1 {
                c.spawn(Node {
                    column_gap: u.v(4.0),
                    ..default()
                })
                .with_children(|l| {
                    for (name, colour, on) in fields {
                        l.spawn((
                            Node {
                                flex_grow: 1.0,
                                flex_basis: px(0),
                                min_width: px(0),
                                height: u.v(if upright { 44.0 } else { 35.0 }),
                                align_items: AlignItems::Center,
                                column_gap: u.v(7.0),
                                padding: UiRect::horizontal(u.v(7.0)),
                                border: u.all(2.0),
                                border_radius: u.round(4.0),
                                overflow: Overflow::clip(),
                                ..default()
                            },
                            BackgroundColor(if *on { CHOSEN } else { CARD }),
                            BorderColor::all(if *on { GOLD } else { LINE }),
                        ))
                        .with_children(|l| {
                            l.spawn((
                                Node {
                                    width: u.v(19.0),
                                    height: u.v(19.0),
                                    border_radius: u.round(3.0),
                                    flex_shrink: 0.0,
                                    ..default()
                                },
                                BackgroundColor(rgb(*colour)),
                            ));
                            l.spawn((
                                Text::new(name),
                                u.head(12.5),
                                TextColor(Color::WHITE),
                                TextLayout::no_wrap(),
                            ));
                        });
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
                for (colour, on, none) in squares {
                    let mut square = g.spawn((
                        Node {
                            width: u.v(44.0),
                            height: u.v(44.0),
                            border: u.all(if *on { 3.0 } else { 1.0 }),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            border_radius: u.round(4.0),
                            ..default()
                        },
                        BackgroundColor(rgb(*colour)),
                        BorderColor::all(if *on { GOLD } else { LINE }),
                    ));
                    if *none {
                        let [r, g, b] = colour.channels().map(u32::from);
                        let dark = r * 3 + g * 6 + b < 1200;
                        square.with_children(|s| {
                            s.spawn((
                                Text::new("–"),
                                u.font(20.0),
                                TextColor(if dark { Color::WHITE } else { DARK }),
                            ));
                        });
                    }
                }
            });
        }
        BlockView::Value { title: t, value } => {
            let tall = if upright { 44.0 } else { 34.0 };
            c.spawn((
                Node {
                    height: u.v(tall),
                    align_items: AlignItems::Center,
                    border_radius: u.round(4.0),
                    padding: UiRect::left(u.v(10.0)),
                    ..default()
                },
                BackgroundColor(CARD),
            ))
            .with_children(|l| {
                l.spawn((
                    Text::new(t),
                    u.font(13.0),
                    TextColor(Color::WHITE),
                    Node {
                        flex_grow: 1.0,
                        ..default()
                    },
                ));
                button(l, u, "−", tall, 16.0);
                l.spawn((
                    Text::new(value),
                    u.font(13.0),
                    TextColor(Color::WHITE),
                    TextLayout::justify(Justify::Center),
                    Node {
                        min_width: u.v(78.0),
                        ..default()
                    },
                ));
                button(l, u, "+", tall, 16.0);
            });
        }
    });
}

fn picture(
    l: &mut ChildSpawnerCommands,
    u: Px,
    card: &CardView,
    upright: bool,
    image: Handle<Image>,
) {
    // (So the race number stays in sight on a phone, and all of the Jersey
    // page on a wide window while something is tried on.)
    let side = if upright { 50.0 } else { 52.0 };
    let on = card.tone == Tone::On;
    let trying = card.tone == Tone::Trying;
    l.spawn((
        Node {
            min_width: px(0),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            padding: u.all(2.0),
            border: u.all(2.0),
            border_radius: u.round(5.0),
            ..default()
        },
        BackgroundColor(if on { CHOSEN } else { CARD }),
        BorderColor::all(match card.tone {
            Tone::On => GOLD,
            Tone::Trying => Color::WHITE,
            _ => LINE,
        }),
    ))
    .with_children(|c| {
        c.spawn((
            Node {
                width: u.v(side),
                height: u.v(side),
                border_radius: u.round(3.0),
                ..default()
            },
            ImageNode::new(image),
        ));
        c.spawn((
            Text::new(&card.name),
            u.head(12.5),
            TextColor(if on { GOLD } else { Color::WHITE }),
            TextLayout::justify(Justify::Center),
        ));
        if !card.word.is_empty() {
            let word = if on {
                format!("√ {}", card.word)
            } else {
                card.word.clone()
            };
            c.spawn((
                Text::new(word),
                u.font(if on || trying { 11.0 } else { WORD_FONT }),
                TextColor(match card.tone {
                    Tone::On => GOLD,
                    Tone::Trying => Color::WHITE,
                    Tone::Plain => DIM,
                    Tone::Price => HEARTS,
                    Tone::Short => HEARTS.with_alpha(0.55),
                }),
                TextLayout::no_wrap(),
            ));
        }
    });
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
}
