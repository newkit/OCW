//! The line of a planned ride whose room is open (spec 3.2.8 stage 9): its
//! name, what it says and two buttons, over whatever the rider looks at.
//!
//! It never lies on anything: after each frame's layout it looks at every
//! drawn UI node, whoever spawned it ([`crate::junction_clear`] does the same
//! for the junction choice), and takes the first free place from the top of
//! the window down, then at its lower edge, then between; first in one row,
//! then as a small card, then in its shortest form. An open page of the menu
//! can fill the window: then its empty ground is a place too, beside its
//! title, never its text or its rows; what lies behind its veil is not kept
//! clear of there, but for the junction choice. The line stays where it is while its
//! place is free. Without any free place it waits unseen. What
//! follows a point of the 3D view ([`PinnedInWorld`]) is not kept clear of.
//!
//! Where it stands and its buttons are is in [`RideLineBoxes`]; the app reads
//! the presses (`ocw_ui::ride_line`).

use bevy::prelude::*;
use bevy::ui::UiSystems;

use crate::junction_clear::{JunctionBox, JunctionClearSet, Paint, SCREEN_SHARE, bounds, touch};
use crate::menu::{FOCUS, MenuBoxes, MenuPanel, MenuTitle};

/// Over the menu (100), under the line of a junction there (102).
const LINE_Z: i32 = 101;
/// Kept free round it when it takes a place (its unit).
const MARGIN: f32 = 1.0;
/// Frames until it looks again after it found no place in any form.
const REST_FRAMES: u32 = 12;
/// The lowest button for a finger (logical px).
const FINGER_PX: f32 = 48.0;

/// The line to draw; `None`: none.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct RideLineView(pub Option<RideLineText>);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RideLineText {
    /// The ride's name.
    pub title: String,
    pub says: String,
    /// The label of its *Join*; without, only the other button.
    pub join: Option<String>,
    /// The label of the button that puts it away.
    pub away: String,
    /// The keys or buttons that do both, as the last device has them.
    pub keys: [String; 2],
    /// The buttons are as high as a finger needs.
    pub finger: bool,
}

/// Where the line is drawn now (window px, logical); `None`: it is not seen.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct RideLineBoxes {
    pub body: Option<Rect>,
    pub join: Option<Rect>,
    pub away: Option<Rect>,
}

/// A UI node that follows a point of the 3D view (a name tag).
#[derive(Component)]
pub struct PinnedInWorld;

/// The line's root (tests).
#[derive(Component)]
pub struct LineRoot;
#[derive(Component)]
struct JoinButton;
#[derive(Component)]
struct AwayButton;

/// Its forms.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Form {
    /// Bell, text, buttons in one row.
    #[default]
    Row,
    /// The buttons under the text.
    Card,
    /// The name and the buttons.
    Short,
}

/// How many forms there are.
const FORMS: u32 = 3;

impl Form {
    fn next(self) -> Self {
        match self {
            Self::Row => Self::Card,
            Self::Card => Self::Short,
            Self::Short => Self::Row,
        }
    }
}

/// What is drawn and how the search for its place goes.
#[derive(Resource, Debug, Default)]
struct Drawn {
    text: Option<RideLineText>,
    form: Form,
    unit: f32,
    root: Option<Entity>,
    /// It is to be drawn in its next form.
    other_form: bool,
    /// Its place (UI px).
    at: Option<Vec2>,
    /// Its place is on the menu's ground.
    on_menu: bool,
    /// Forms tried since it last had one; the frames it rests.
    tried: u32,
    rest: u32,
}

pub(crate) fn plugin(app: &mut App) {
    app.init_resource::<RideLineView>()
        .init_resource::<RideLineBoxes>()
        .init_resource::<Drawn>()
        .add_systems(
            PostUpdate,
            (
                draw.before(UiSystems::Prepare).before(UiSystems::Content),
                place
                    .after(UiSystems::PostLayout)
                    .after(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate)
                    .before(JunctionClearSet),
            ),
        );
}

/// Its unit in UI px: a hundredth of the window's height, less in an upright
/// window.
fn unit(window: Option<&Window>, safe: Option<&crate::safe_area::SafeArea>, scale: f32) -> f32 {
    let size = window.map_or(Vec2::new(1280.0, 720.0), |w| {
        crate::safe_area::ui_area(w, safe).1
    });
    (size.y.min(size.x * 0.75) / 100.0).max(4.4) / scale.max(0.1)
}

#[allow(clippy::too_many_arguments)] // a Bevy system
fn draw(
    mut commands: Commands,
    view: Res<RideLineView>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    safe: Option<Res<crate::safe_area::SafeArea>>,
    scale: Option<Res<UiScale>>,
    mut images: Option<ResMut<Assets<Image>>>,
    mut bell: Local<Option<Handle<Image>>>,
    mut drawn: ResMut<Drawn>,
) {
    let k = scale.map_or(1.0, |s| s.0);
    let u = unit(windows.single().ok(), safe.as_deref(), k);
    let (same_text, same_unit) = (drawn.text == view.0, (drawn.unit - u).abs() < 0.01);
    if same_text && same_unit && !drawn.other_form && drawn.root.is_some() == view.0.is_some() {
        return;
    }
    if let Some(e) = drawn.root.take() {
        commands.entity(e).despawn();
    }
    let new = drawn.text.is_none();
    drawn.other_form = false;
    drawn.text = view.0.clone();
    drawn.unit = u;
    let Some(t) = &view.0 else {
        *drawn = Drawn::default();
        return;
    };
    if new || !same_unit {
        (drawn.form, drawn.at, drawn.tried, drawn.rest) = (Form::Row, None, 0, 0);
    }
    if bell.is_none()
        && let Some(images) = images.as_deref_mut()
    {
        *bell = Some(images.add(crate::room_icons::row_image(crate::menu::RowIcon::Bell)));
    }
    let root = spawn(&mut commands, t, drawn.form, u, k, bell.clone(), drawn.at);
    drawn.root = Some(root);
}

fn spawn(
    commands: &mut Commands,
    t: &RideLineText,
    form: Form,
    u: f32,
    scale: f32,
    bell: Option<Handle<Image>>,
    at: Option<Vec2>,
) -> Entity {
    let p = |n: f32| px(n * u);
    let heading = |n: f32| crate::font::heading(FontSize::Px(n * u));
    let plain = |n: f32| TextFont {
        font_size: FontSize::Px(n * u),
        ..default()
    };
    let button = |row: &mut ChildSpawnerCommands, label: &str, key: &str, first: bool| {
        let (ground, ink, faint) = if first {
            (
                FOCUS,
                Color::srgb(0.08, 0.08, 0.08),
                Color::srgb(0.16, 0.14, 0.08),
            )
        } else {
            (
                Color::srgba(1.0, 1.0, 1.0, 0.14),
                Color::WHITE,
                Color::srgba(1.0, 1.0, 1.0, 0.72),
            )
        };
        let mut b = row.spawn((
            Node {
                padding: UiRect::axes(p(1.6), p(0.8)),
                min_height: if t.finger {
                    px(FINGER_PX / scale)
                } else {
                    p(5.0)
                },
                min_width: if t.finger {
                    px(FINGER_PX / scale)
                } else {
                    p(6.0)
                },
                column_gap: p(1.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                border_radius: BorderRadius::all(p(1.0)),
                ..default()
            },
            BackgroundColor(ground),
        ));
        b.with_children(|b| {
            b.spawn((
                Text::new(label.to_owned()),
                heading(2.9),
                TextColor(ink),
                bevy::text::TextLayout::no_wrap(),
            ));
            if !key.is_empty() {
                b.spawn((
                    Text::new(key.to_owned()),
                    plain(2.0),
                    TextColor(faint),
                    bevy::text::TextLayout::no_wrap(),
                ));
            }
        });
        if first {
            b.insert(JoinButton);
        } else {
            b.insert(AwayButton);
        }
    };
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(at.map_or(0.0, |a| a.x)),
                top: px(at.map_or(0.0, |a| a.y)),
                max_width: if form == Form::Card {
                    p(66.0)
                } else {
                    Val::Auto
                },
                padding: UiRect::axes(p(2.0), p(1.2)),
                column_gap: p(2.4),
                row_gap: p(1.0),
                flex_direction: if form == Form::Card {
                    FlexDirection::Column
                } else {
                    FlexDirection::Row
                },
                align_items: if form == Form::Card {
                    AlignItems::Stretch
                } else {
                    AlignItems::Center
                },
                border: UiRect::all(p(0.25)),
                border_radius: BorderRadius::all(p(1.4)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.04, 0.05, 0.07, 0.93)),
            BorderColor::all(FOCUS.with_alpha(0.75)),
            GlobalZIndex(LINE_Z),
            // Until it has its place.
            Visibility::Hidden,
            crate::workshop::KeepInWorkshop,
            LineRoot,
            Name::new("ride-line"),
        ))
        .with_children(|root| {
            root.spawn(Node {
                column_gap: p(1.6),
                align_items: AlignItems::Center,
                ..default()
            })
            .with_children(|row| {
                if form != Form::Short
                    && let Some(image) = bell
                {
                    row.spawn((
                        Node {
                            width: p(4.4),
                            height: p(4.4),
                            flex_shrink: 0.0,
                            ..default()
                        },
                        ImageNode::new(image).with_color(FOCUS),
                    ));
                }
                row.spawn(Node {
                    flex_direction: FlexDirection::Column,
                    ..default()
                })
                .with_children(|c| {
                    c.spawn((
                        Text::new(t.title.clone()),
                        heading(2.9),
                        TextColor(Color::WHITE),
                    ));
                    if form != Form::Short || t.join.is_none() {
                        c.spawn((
                            Text::new(t.says.clone()),
                            plain(2.2),
                            TextColor(Color::srgba(1.0, 1.0, 1.0, 0.86)),
                        ));
                    }
                });
            });
            root.spawn(Node {
                column_gap: p(1.2),
                justify_content: JustifyContent::End,
                flex_shrink: 0.0,
                ..default()
            })
            .with_children(|row| {
                if let Some(j) = &t.join {
                    button(row, j, &t.keys[0], true);
                }
                button(row, &t.away, &t.keys[1], false);
            });
        })
        .id()
}

/// The places looked at for a box of `size` in `area`, the best first: from
/// the top down to two fifths, from the lower edge up as far, then between.
fn places(size: Vec2, area: Vec2, unit: f32) -> impl Iterator<Item = Vec2> {
    let m = MARGIN * unit;
    let room = area - size - 2.0 * m;
    let steps = if room.min_element() < 0.0 {
        0
    } else {
        (room.y / (2.0 * unit)) as usize + 2
    };
    let y = move |i: usize| m + (i as f32 * 2.0 * unit).min(room.y);
    let top = move |i: &usize| y(*i) + size.y * 0.5 <= 0.4 * area.y;
    let low = move |i: &usize| y(*i) + size.y * 0.5 >= 0.6 * area.y;
    let rows = (0..steps)
        .filter(top)
        .chain((0..steps).rev().filter(low))
        .chain((0..steps).filter(move |i| !top(i) && !low(i)));
    rows.flat_map(move |i| [0.5, 0.25, 0.75, 0.0, 1.0].map(|x| Vec2::new(m + x * room.x, y(i))))
}

type LineNode = (
    Entity,
    &'static ComputedNode,
    &'static UiGlobalTransform,
    &'static mut Node,
    &'static mut Visibility,
);

#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system
fn place(
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    safe: Option<Res<crate::safe_area::SafeArea>>,
    scale: Option<Res<UiScale>>,
    junction: Option<Res<JunctionBox>>,
    menu: Option<Res<MenuBoxes>>,
    mut line: Query<LineNode, With<LineRoot>>,
    nodes: Query<
        (
            Entity,
            &ComputedNode,
            &UiGlobalTransform,
            &InheritedVisibility,
            Paint,
            Option<&ComputedUiTargetCamera>,
        ),
        Without<LineRoot>,
    >,
    cameras: Query<&ComputedUiTargetCamera, With<LineRoot>>,
    parents: Query<&ChildOf>,
    not: Query<(), Or<(With<LineRoot>, With<PinnedInWorld>)>>,
    children: Query<&Children>,
    spans: Query<&TextSpan>,
    (join, away): (
        Query<(&ComputedNode, &UiGlobalTransform), With<JoinButton>>,
        Query<(&ComputedNode, &UiGlobalTransform), With<AwayButton>>,
    ),
    (ground, opened, title): (
        Query<(&ComputedNode, &InheritedVisibility), With<MenuPanel>>,
        Query<(), With<crate::junction_clear::OpenedOverRide>>,
        Query<&bevy::text::TextLayoutInfo, With<MenuTitle>>,
    ),
    mut drawn: ResMut<Drawn>,
    mut out: ResMut<RideLineBoxes>,
) {
    let mut boxes = RideLineBoxes::default();
    let root = drawn.root.and_then(|e| line.get_mut(e).ok());
    if let Some((root, c, t, mut node, mut shown)) = root
        && !c.is_empty()
        && let Ok(window) = windows.single()
    {
        let k = scale.map_or(1.0, |s| s.0);
        let inverse = c.inverse_scale_factor();
        // UI px and the window's logical px, and back to the layout's own.
        let logical = inverse * k;
        let (off, area) = crate::safe_area::ui_area(window, safe.as_deref());
        let whole = area / logical;
        let own = bounds(c, t, 0.0);
        let on = |c: Option<&ComputedUiTargetCamera>| c.and_then(ComputedUiTargetCamera::get);
        let camera = on(cameras.get(root).ok());
        let words = |e: Entity, text: Option<&Text>| {
            text.is_some_and(|t| {
                !t.0.is_empty()
                    || children
                        .iter_descendants(e)
                        .any(|c| spans.get(c).is_ok_and(|s| !s.0.is_empty()))
            })
        };
        let page = ground.iter().any(|(c, v)| v.get() && !c.is_empty());
        // (With what is only the menu's ground, or behind its veil.)
        let mut taken: Vec<(Rect, bool)> = Vec::new();
        for (e, c, t, v, paint, cam) in &nodes {
            if c.is_empty() || !v.get() || on(cam) != camera {
                continue;
            }
            // (A veil over the whole window is no thing on it.)
            let screen = (c.size() / whole).min_element() >= SCREEN_SHARE;
            if screen
                || !paint.draws(c, words(e, paint.text))
                || not.contains(e)
                || parents.iter_ancestors(e).any(|a| not.contains(a))
            {
                continue;
            }
            let mut r = bounds(c, t, paint.outline(c));
            // The title's node is as wide as its panel, its words are not.
            if let Ok(words) = title.get(e) {
                r.max.x = r.max.x.min(r.min.x + words.size.x);
            }
            let behind = || !parents.iter_ancestors(e).any(|a| opened.contains(a));
            taken.push((r, page && (ground.contains(e) || behind())));
        }
        let back = |r: Rect| Rect::from_corners((r.min - off) / logical, (r.max - off) / logical);
        taken.extend(junction.and_then(|j| j.rect).map(|r| (back(r), false)));
        // Things of the room that are pressed (the calendar's days).
        let of = |r: &[f32; 4]| {
            Rect::from_corners(Vec2::new(r[0], r[1]), Vec2::new(r[0] + r[2], r[1] + r[3]))
        };
        taken.extend(
            menu.iter()
                .flat_map(|m| &m.beside)
                .map(|(_, r)| (back(of(r)), false)),
        );
        let slack = 0.5 / inverse;
        let free = |r: Rect, wide: f32, on_menu: bool| {
            !(taken.iter())
                .any(|(t, menu)| touch(r.inflate(wide), *t, slack) && !(*menu && on_menu))
        };
        let inside = own.min.min_element() >= -slack && (whole - own.max).min_element() >= -slack;
        // (Placed last frame, laid out there now?)
        let there = drawn
            .at
            .is_some_and(|a| (a / inverse - own.min).abs().max_element() < 1.5);
        if drawn.at.is_some() && !there {
            // One frame until the layout has it.
        } else if there && inside && free(own, 0.0, drawn.on_menu) {
            shown.set_if_neq(Visibility::Inherited);
            // (Drawn from the frame after it was shown.)
            let on_window =
                |r: Rect| Rect::from_corners(r.min * logical + off, r.max * logical + off);
            let part = |q: Option<(&ComputedNode, &UiGlobalTransform)>| {
                q.map(|(c, t)| on_window(bounds(c, t, 0.0)))
            };
            boxes = RideLineBoxes {
                body: Some(on_window(own)),
                join: part(join.iter().next()),
                away: part(away.iter().next()),
            };
            let d = drawn.bypass_change_detection();
            (d.tried, d.rest) = (0, 0);
        } else if drawn.rest > 0 {
            shown.set_if_neq(Visibility::Hidden);
            drawn.bypass_change_detection().rest -= 1;
        } else {
            shown.set_if_neq(Visibility::Hidden);
            let unit = drawn.unit / inverse;
            let size = own.size();
            // (Each form beside the menu first, then each on its ground.)
            let on_menu = drawn.tried % (2 * FORMS) >= FORMS;
            let at = places(size, whole, unit).find(|p| {
                free(
                    Rect::from_corners(*p, *p + size),
                    MARGIN * unit * 0.5,
                    on_menu,
                )
            });
            if let Some(at) = at {
                let at = at * inverse;
                (node.left, node.top) = (px(at.x), px(at.y));
                let d = drawn.bypass_change_detection();
                (d.at, d.on_menu) = (Some(at), on_menu);
            } else {
                // The next form, or a rest after the last.
                drawn.at = None;
                drawn.tried += 1;
                drawn.form = drawn.form.next();
                drawn.rest = if drawn.tried.is_multiple_of(2 * FORMS) {
                    REST_FRAMES
                } else {
                    0
                };
                drawn.other_form = true;
            }
        }
    }
    out.set_if_neq(boxes);
}
