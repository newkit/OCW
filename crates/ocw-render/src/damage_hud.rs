//! The bike's and the rider's status in the HUD (spec 14 Phase 12F, K5;
//! decided in chat 2026-12-21: "whenever the damage and collision is
//! turned on, show the bike status and the rider status in the HUD"): a
//! compact widget in the bike computer's panel – a rider silhouette and a
//! bike silhouette, each with its bar, its percentage and its level word
//! ("hurt", "scratched") with the rider's effect on the ride ("−6 %
//! power"); a line of the bike's part groups, each with its state ("●
//! Frame ok", "◆ Wheels damaged", "■ Tyres flat": ok / worn / damaged /
//! flat / broken); and one line per damaged part with its effect ("rear
//! wheel buckled: +25 % rolling resistance"). The status colours (good /
//! warning / serious / critical: green, amber, orange, red) always come
//! with an icon and a word, never colour alone; the damaged parts light up
//! on the bike icon; on a hit the icon and the hit group flash, the bar
//! drops with an animation and the loss shows for 2 s ("−12 % bike").
//!
//! Since the status line (spec 3.2 *The status line*, H1) the HUD's top
//! shows the two conditions as icons there (`crate::status_line`); since
//! H2 this widget is on the navi's Status screen
//! (`crate::navi_screens`), which shows by itself for 5 s after a crash
//! or a hit – the collapsed block under the status line is gone.
//!
//! The app computes everything (Bevy-free, `ocw_client::damage`): the
//! widget only lays out [`DamageWidgetView`]. **Shown exactly while damage
//! can happen** – the server's damage in force, which needs collisions on
//! as well as `ride.damage` on (or an organiser's rules saying so) – also
//! at 100 % before any hit; hidden otherwise ([`crate::RideView::damage`]
//! `None`) and with `hud off` (it is part of the bike computer's panel,
//! which the navigation map, the junction picker's notice and the
//! top-right column already keep clear of). The icons are drawn in code
//! ([`crate::damage_icon`]): a side-view bicycle whose parts are tinted
//! layers, and a small rider.

use bevy::prelude::*;
use ocw_sim::damage::{PARTS, Status};

use crate::damage_icon::{
    self, BIKE_ICON, BIKE_LAYERS, BikeLayer, RIDER_ICON, bike_shapes, rider_shapes,
};

/// One meter of the widget.
#[derive(Debug, Clone, PartialEq)]
pub struct MeterView {
    /// The bar as shown (0–1; it drops with an animation after a hit).
    pub shown: f32,
    /// The condition (whole per cent).
    pub pct: u32,
    /// The level word ("hurt", "scratched").
    pub word: String,
    pub status: Status,
    /// The icon's flash after a hit (0–1).
    pub flash: f32,
}

/// The part groups of the status line, in their order.
pub const GROUPS: usize = 5;

/// One group of the bike's parts in the status line ("◆ Wheels damaged").
#[derive(Debug, Clone, PartialEq)]
pub struct PartGroupView {
    /// "Frame", "Wheels", "Tyres", "Chain", "Bars".
    pub name: &'static str,
    /// "ok", "worn", "damaged", "flat", "broken".
    pub word: &'static str,
    pub status: Status,
    /// The flash after a hit that damaged this group (0–1).
    pub flash: f32,
}

/// What the widget shows (spec 14 Phase 12F).
#[derive(Debug, Clone, PartialEq)]
pub struct DamageWidgetView {
    pub rider: MeterView,
    pub bike: MeterView,
    /// The rider's effect on the ride ("−6 % power", "at most 50 %
    /// power"); `None`: none.
    pub rider_effect: Option<String>,
    /// Each part's light on the bike icon (`None`: fine), by
    /// [`Part::index`](ocw_sim::damage::Part::index).
    pub parts: [Option<Status>; PARTS],
    /// The part groups' states (frame, wheels, tyres, chain, bars).
    pub groups: Vec<PartGroupView>,
    /// The damaged parts with their effects ("rear wheel buckled: +25 %
    /// rolling resistance").
    pub labels: Vec<String>,
    /// The last hit's loss for 2 s ("−12 % bike").
    pub loss: Option<String>,
    /// A stop under way ("Medical stop: 42 s").
    pub stop: Option<String>,
}

pub struct DamageHudPlugin;

/// The room the widget's content has (UI px; the navi's Status screen
/// sets it each frame; 0: as wide as needed).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct WidgetRoom(pub f32);

/// The widget without its line of part groups (the navi's Status screen on
/// a phone held sideways has no height for it; the notes under it name
/// every damaged part).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct WidgetBrief(pub bool);

impl DamageWidgetView {
    /// The view as drawn while [`WidgetBrief`] is on.
    pub fn brief(&self) -> Self {
        Self {
            groups: Vec::new(),
            ..self.clone()
        }
    }
}

impl Plugin for DamageHudPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<WidgetRoom>()
            .init_resource::<WidgetBrief>()
            .add_systems(Startup, make_icons)
            .add_systems(Update, (show_icons, update_widget));
    }
}

/// The widget's root (spawned as the last child of the bike computer's
/// panel, so it moves and hides with it).
#[derive(Component)]
pub struct DamageWidget;

/// The row of the meters and the parts line (the parts under the meters
/// in a narrow panel).
#[derive(Component)]
struct TopRow;

/// The row of the two meters (stacked on a very narrow panel).
#[derive(Component)]
struct Meters;

/// A coloured piece of an icon or a bar.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    /// The rider silhouette.
    Rider,
    /// A bar's fill; its background block (flashes).
    RiderFill,
    BikeFill,
    RiderBlock,
    BikeBlock,
    /// A layer of the bike icon: a part (wheels, tyres, the chain, the
    /// bars, the frame) or the saddle.
    Bike(BikeLayer),
}

#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    RiderHead,
    RiderWord,
    BikeHead,
    BikeWord,
    Labels,
    Loss,
    /// The parts line's root (its spans: [`GroupSpan`]).
    Groups,
}

/// A span of the parts line: group `0`'s icon (with the separator or line
/// break before it) or its name and word.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
struct GroupSpan(usize, bool);

/// The icons' images (made at startup; absent without an asset server, as
/// in headless tests).
#[derive(Resource, Debug, Clone)]
struct DamageIcons {
    rider: Handle<Image>,
    bike: Vec<(BikeLayer, Handle<Image>)>,
}

/// The silhouette's colour of a fine part (light grey).
const FINE: Color = Color::srgb(0.78, 0.80, 0.82);
/// The text colour of a part group that is fine.
const GROUP_FINE: Color = Color::srgb(0.82, 0.84, 0.86);

/// The widget's measures (UI px), for the layout and the fit test: small,
/// as the bike computer's small lines (spec 12F, 2026-12-21: "readable but
/// small").
pub const BAR_W: f32 = 84.0;
const BAR_H: f32 = 6.0;
const TEXT_FONT: f32 = 15.0;
const LABEL_FONT: f32 = 14.0;
const GROUP_FONT: f32 = 14.0;
const LOSS_FONT: f32 = 16.0;
/// The icons are drawn at three quarters of their images' size.
pub const ICON_SHOWN: f32 = 0.75;
/// Between the widget's blocks side by side, and one above the other.
const BLOCK_GAP: f32 = 12.0;
const ROW_GAP: f32 = 3.0;
const ICON_GAP: f32 = 6.0;
/// The widget's padding, a block's padding, the margin above it.
const WIDGET_PAD: f32 = 5.0;
const BLOCK_PAD: f32 = 3.0;
const WIDGET_MARGIN: f32 = 4.0;
/// Between two part groups on one line.
const GROUP_SEP: &str = "   ";

pub fn status_color(s: Status) -> Color {
    let [r, g, b] = s.rgb();
    Color::srgb(r, g, b)
}

/// "▲ hurt" – the icon with the word.
pub fn level_text(m: &MeterView) -> String {
    format!("{} {}", m.status.icon(), m.word)
}

/// "◆ Wheels damaged" – a group's icon, name and word.
pub fn group_text(g: &PartGroupView) -> String {
    format!("{} {} {}", g.status.icon(), g.name, g.word)
}

fn make_icons(mut commands: Commands, images: Option<ResMut<Assets<Image>>>) {
    let Some(mut images) = images else { return };
    let rider = images.add(damage_icon::mask_image(&rider_shapes(), RIDER_ICON));
    let bike = BIKE_LAYERS
        .into_iter()
        .map(|l| {
            (
                l,
                images.add(damage_icon::mask_image(&bike_shapes(l), BIKE_ICON)),
            )
        })
        .collect();
    commands.insert_resource(DamageIcons { rider, bike });
}

/// Puts the icons' images on their layers (once they exist).
fn show_icons(icons: Option<Res<DamageIcons>>, mut layers: Query<(&Piece, &mut ImageNode)>) {
    let Some(icons) = icons else { return };
    for (p, mut img) in &mut layers {
        let want = match p {
            Piece::Rider => &icons.rider,
            Piece::Bike(l) => match icons.bike.iter().find(|(k, _)| k == l) {
                Some((_, h)) => h,
                None => continue,
            },
            _ => continue,
        };
        if img.image != *want {
            img.image = want.clone();
        }
    }
}

fn bar(parent: &mut ChildSpawnerCommands, fill: Piece) {
    parent
        .spawn((
            Node {
                width: px(BAR_W),
                height: px(BAR_H),
                border_radius: BorderRadius::all(px(2)),
                ..default()
            },
            BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.22)),
        ))
        .with_child((
            Node {
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                border_radius: BorderRadius::all(px(2)),
                ..default()
            },
            BackgroundColor(FINE),
            fill,
        ));
}

fn small_text(line: Line, size: f32) -> impl Bundle {
    (
        Text::new(""),
        TextFont {
            font_size: size.into(),
            ..default()
        },
        TextColor(Color::srgb(0.9, 0.9, 0.9)),
        line,
    )
}

/// An image layer filling its icon (the image comes from [`show_icons`]).
fn layer(piece: Piece) -> impl Bundle {
    (
        Node {
            position_type: PositionType::Absolute,
            left: px(0),
            top: px(0),
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            ..default()
        },
        ImageNode::default().with_color(FINE),
        piece,
    )
}

/// A meter's block: the icon (its layers), then the head, the bar and the
/// word.
fn block(
    row: &mut ChildSpawnerCommands,
    block: Piece,
    icon: Vec2,
    layers: &[Piece],
    lines: (Line, Piece, Line),
) {
    let icon = icon * ICON_SHOWN;
    row.spawn((
        Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: px(ICON_GAP),
            padding: UiRect::all(px(BLOCK_PAD)),
            border_radius: BorderRadius::all(px(4)),
            ..default()
        },
        BackgroundColor(Color::NONE),
        block,
    ))
    .with_children(|b| {
        b.spawn(Node {
            width: px(icon.x),
            height: px(icon.y),
            flex_shrink: 0.0,
            ..default()
        })
        .with_children(|i| {
            for l in layers {
                i.spawn(layer(*l));
            }
        });
        b.spawn(Node {
            flex_direction: FlexDirection::Column,
            row_gap: px(1),
            min_width: px(BAR_W),
            ..default()
        })
        .with_children(|c| {
            c.spawn(small_text(lines.0, TEXT_FONT));
            bar(c, lines.1);
            c.spawn(small_text(lines.2, TEXT_FONT));
        });
    });
}

/// Spawns the widget (hidden until the view has damage) under `parent`.
pub fn spawn_widget(parent: &mut ChildSpawnerCommands) {
    parent
        .spawn((
            Node {
                display: Display::None,
                // The meters with the parts line, then the notes (the
                // loss, the stop, the damaged parts with their effects);
                // no flex wrap: the bike computer's panel did not grow
                // with a wrapped line ([`widget_layout`] decides).
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::FlexStart,
                row_gap: px(ROW_GAP),
                margin: UiRect::top(px(WIDGET_MARGIN)),
                padding: UiRect::all(px(WIDGET_PAD)),
                border_radius: BorderRadius::all(px(6)),
                ..default()
            },
            // Darker than the panel: the status colours read on it.
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.45)),
            DamageWidget,
        ))
        .with_children(|root| {
            root.spawn((
                Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: px(BLOCK_GAP),
                    row_gap: px(ROW_GAP),
                    ..default()
                },
                TopRow,
            ))
            .with_children(|top| {
                // The two meters: side by side, or stacked on a very
                // narrow panel.
                top.spawn((
                    Node {
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::FlexStart,
                        column_gap: px(BLOCK_GAP),
                        row_gap: px(ROW_GAP),
                        ..default()
                    },
                    Meters,
                ))
                .with_children(|m| {
                    block(
                        m,
                        Piece::RiderBlock,
                        RIDER_ICON,
                        &[Piece::Rider],
                        (Line::RiderHead, Piece::RiderFill, Line::RiderWord),
                    );
                    let layers: Vec<Piece> = BIKE_LAYERS.into_iter().map(Piece::Bike).collect();
                    block(
                        m,
                        Piece::BikeBlock,
                        BIKE_ICON,
                        &layers,
                        (Line::BikeHead, Piece::BikeFill, Line::BikeWord),
                    );
                });
                // The parts line: an icon span and a name span per group.
                top.spawn((small_text(Line::Groups, GROUP_FONT), Node::default()))
                    .with_children(|t| {
                        for g in 0..GROUPS {
                            for icon in [true, false] {
                                t.spawn((
                                    TextSpan::new(""),
                                    TextFont {
                                        font_size: GROUP_FONT.into(),
                                        ..default()
                                    },
                                    TextColor(GROUP_FINE),
                                    GroupSpan(g, icon),
                                ));
                            }
                        }
                    });
            });
            // The stop, the last hit's loss and the damaged parts.
            root.spawn(Node {
                flex_direction: FlexDirection::Column,
                row_gap: px(1),
                ..default()
            })
            .with_children(|c| {
                c.spawn(small_text(Line::Loss, LOSS_FONT));
                c.spawn(small_text(Line::Labels, LABEL_FONT));
            });
        });
}

/// The colour of a bike icon layer: a damaged part in its status colour,
/// a fine part and the saddle grey.
fn layer_color(view: &DamageWidgetView, l: BikeLayer) -> Color {
    match l {
        BikeLayer::Part(p) => view.parts[p.index()].map_or(FINE, status_color),
        BikeLayer::Saddle => FINE,
    }
}

/// The text lines of the widget (tests, screen readers later): the
/// rider's head and word (with the effect), the bike's head and word, the
/// notes (the stop first, then the damaged parts), the loss, and the
/// parts line (one line, groups split by [`GROUP_SEP`]).
pub fn lines(view: &DamageWidgetView) -> [String; 7] {
    let mut labels = view.labels.join("\n");
    if let Some(s) = &view.stop {
        labels = if labels.is_empty() {
            s.clone()
        } else {
            format!("{s}\n{labels}")
        };
    }
    let rider_word = rider_word(view, None);
    [
        format!("Rider {} %", view.rider.pct),
        rider_word,
        format!("Bike {} %", view.bike.pct),
        level_text(&view.bike),
        labels,
        view.loss.clone().unwrap_or_default(),
        groups_line(view, GROUPS),
    ]
}

/// The parts line with at most `per_line` groups on a line.
pub fn groups_line(view: &DamageWidgetView, per_line: usize) -> String {
    let mut out = String::new();
    for (i, g) in view.groups.iter().enumerate() {
        out.push_str(group_sep(i, per_line));
        out.push_str(&group_text(g));
    }
    out
}

/// What goes before group `i`: nothing, the separator, or a line break.
fn group_sep(i: usize, per_line: usize) -> &'static str {
    if i == 0 {
        ""
    } else if i.is_multiple_of(per_line.max(1)) {
        "\n"
    } else {
        GROUP_SEP
    }
}

/// How the widget is laid out in a panel whose content may be `room` px
/// wide (UI px; 0 or less: not known yet, as wide as needed): the meters
/// side by side unless they do not fit, the parts line beside them unless
/// it does not fit, then wrapped to fewer groups a line; and the widget's
/// size then (UI px, with its padding and the margin above it). Text is
/// measured as Bevy's monospaced estimate (0.6 em a character, lines of
/// 1.2 em).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WidgetLayout {
    /// The bike's meter under the rider's.
    pub meters_stacked: bool,
    /// The parts line under the meters.
    pub groups_below: bool,
    /// Part groups on one line of the parts line.
    pub groups_per_line: usize,
    /// The rider's effect under the word, broken into lines of at most
    /// this many characters (a narrow room: the navi's Status screen on a
    /// phone); `None`: beside the word.
    pub effect_below: Option<usize>,
    pub size: Vec2,
}

/// The rider's word with its effect beside it, or (`below`: lines of at
/// most that many characters, broken between words) under it.
pub fn rider_word(view: &DamageWidgetView, below: Option<usize>) -> String {
    match (&view.rider_effect, below) {
        (Some(e), Some(n)) => {
            let mut out = level_text(&view.rider);
            let mut line = 0;
            for w in e.split(' ') {
                let len = w.chars().count();
                if line > 0 && line + 1 + len <= n {
                    out.push(' ');
                    line += 1;
                } else {
                    out.push('\n');
                    line = 0;
                }
                out.push_str(w);
                line += len;
            }
            out
        }
        (Some(e), None) => format!("{} · {e}", level_text(&view.rider)),
        (None, _) => level_text(&view.rider),
    }
}

pub fn widget_layout(view: &DamageWidgetView, room: f32) -> WidgetLayout {
    let chars = |s: &str| s.chars().count() as f32;
    let text_w =
        |lines: &[&str], font: f32| lines.iter().map(|l| chars(l)).fold(0.0, f32::max) * font * 0.6;
    let [
        rider_head,
        rider_word,
        bike_head,
        bike_word,
        labels,
        loss,
        _,
    ] = lines(view);
    let meter_h = 2.0 * BLOCK_PAD + 2.0 * TEXT_FONT * 1.2 + BAR_H + 2.0;
    let meter = |icon: Vec2, head: &str, word: &str| {
        let icon = icon * ICON_SHOWN;
        let rows: Vec<&str> = std::iter::once(head).chain(word.lines()).collect();
        let text = text_w(&rows, TEXT_FONT).max(BAR_W);
        let h = meter_h + (rows.len() as f32 - 2.0).max(0.0) * TEXT_FONT * 1.2;
        Vec2::new(
            2.0 * BLOCK_PAD + icon.x + ICON_GAP + text,
            h.max(2.0 * BLOCK_PAD + icon.y),
        )
    };
    let groups = |per_line: usize| {
        let line = groups_line(view, per_line);
        let rows: Vec<&str> = line.lines().collect();
        Vec2::new(
            text_w(&rows, GROUP_FONT),
            rows.len() as f32 * GROUP_FONT * 1.2,
        )
    };
    let label_lines: Vec<&str> = labels.lines().filter(|l| !l.is_empty()).collect();
    let notes = Vec2::new(
        text_w(&label_lines, LABEL_FONT).max(text_w(&[&loss], LOSS_FONT)),
        if loss.is_empty() {
            0.0
        } else {
            LOSS_FONT * 1.2
        } + label_lines.len() as f32 * LABEL_FONT * 1.2,
    );
    let room = if room > 0.0 {
        room - 2.0 * WIDGET_PAD
    } else {
        f32::INFINITY
    };
    let mut rider = meter(RIDER_ICON, &rider_head, &rider_word);
    let effect_below = (view.rider_effect.is_some() && rider.x > room).then(|| {
        let text = room - 2.0 * BLOCK_PAD - RIDER_ICON.x * ICON_SHOWN - ICON_GAP;
        ((text / (TEXT_FONT * 0.6)).floor() as usize).max(8)
    });
    if effect_below.is_some() {
        rider = meter(
            RIDER_ICON,
            &rider_head,
            &self::rider_word(view, effect_below),
        );
    }
    let bike = meter(BIKE_ICON, &bike_head, &bike_word);
    let beside = |a: Vec2, b: Vec2| Vec2::new(a.x + BLOCK_GAP + b.x, a.y.max(b.y));
    let below = |a: Vec2, b: Vec2| {
        if b.y <= 0.0 {
            a
        } else {
            Vec2::new(a.x.max(b.x), a.y + ROW_GAP + b.y)
        }
    };
    let meters_stacked = beside(rider, bike).x > room;
    let meters = if meters_stacked {
        below(rider, bike)
    } else {
        beside(rider, bike)
    };
    let n = view.groups.len().max(1);
    let groups_below = view.groups.is_empty() || beside(meters, groups(n)).x > room;
    let groups_per_line = if groups_below {
        // The most groups a line that fit (at least one), the lines
        // balanced (5 → 3 + 2, not 4 + 1).
        (1..=n)
            .rev()
            .find(|k| groups(*k).x <= room)
            .map_or(1, |k| n.div_ceil(n.div_ceil(k)))
    } else {
        n
    };
    let top = if groups_below {
        below(meters, groups(groups_per_line))
    } else {
        beside(meters, groups(n))
    };
    let inner = below(top, notes);
    WidgetLayout {
        meters_stacked,
        groups_below,
        groups_per_line,
        effect_below,
        size: inner + Vec2::splat(2.0 * WIDGET_PAD) + Vec2::new(0.0, WIDGET_MARGIN),
    }
}

/// The widget's size (UI px) for `view` in a panel whose content may be
/// `room` px wide ([`widget_layout`]).
pub fn widget_size(view: &DamageWidgetView, room: f32) -> Vec2 {
    widget_layout(view, room).size
}

/// The widget's height (UI px) in `room` with its notes wrapped to the
/// room (the navi's Status screen is narrower than a note's line): the
/// layout's height plus a line for every note line that wraps.
pub fn wrapped_height(view: &DamageWidgetView, room: f32) -> f32 {
    let l = widget_layout(view, room);
    let inner = (room - 2.0 * WIDGET_PAD).max(1.0);
    let [_, _, _, _, labels, loss, _] = lines(view);
    let extra = |text: &str, font: f32| {
        text.lines()
            .filter(|t| !t.is_empty())
            .map(|t| {
                let w = t.chars().count() as f32 * font * 0.6;
                ((w / inner).ceil() - 1.0).max(0.0) * font * 1.2
            })
            .sum::<f32>()
    };
    l.size.y + extra(&labels, LABEL_FONT) + extra(&loss, LOSS_FONT)
}

/// A part group's name colour: grey when fine, its status colour when
/// not, brightened towards white while it flashes after a hit.
fn group_color(g: &PartGroupView, still: bool) -> Color {
    let base = match g.status {
        Status::Good => GROUP_FINE,
        s => status_color(s),
    };
    if still || g.flash <= 0.0 {
        return base;
    }
    let t = g.flash.clamp(0.0, 1.0);
    let b = base.to_srgba();
    Color::srgb(
        b.red + (1.0 - b.red) * t,
        b.green + (1.0 - b.green) * t,
        b.blue + (1.0 - b.blue) * t,
    )
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system: disjoint UI queries
fn update_widget(
    view: Res<crate::RideView>,
    mut root: Query<
        &mut Node,
        (
            With<DamageWidget>,
            Without<Piece>,
            Without<Meters>,
            Without<TopRow>,
        ),
    >,
    mut meters: Query<
        &mut Node,
        (
            With<Meters>,
            Without<DamageWidget>,
            Without<Piece>,
            Without<TopRow>,
        ),
    >,
    mut top_row: Query<
        &mut Node,
        (
            With<TopRow>,
            Without<DamageWidget>,
            Without<Piece>,
            Without<Meters>,
        ),
    >,
    mut pieces: Query<
        (
            &Piece,
            Option<&mut BackgroundColor>,
            Option<&mut ImageNode>,
            &mut Node,
        ),
        (Without<DamageWidget>, Without<Meters>, Without<TopRow>),
    >,
    mut texts: Query<(&Line, &mut Text, &mut TextColor)>,
    mut spans: Query<(&GroupSpan, &mut TextSpan, &mut TextColor), Without<Line>>,
    access: Option<Res<crate::access::Accessibility>>,
    (room, brief): (Option<Res<WidgetRoom>>, Option<Res<WidgetBrief>>),
    shown: Option<Res<crate::navi_screens::NaviShown>>,
) {
    // On the navi's Status screen (spec 3.2 H2); a widget without the
    // navi (tests) shows while damage is on.
    let open = shown.is_none_or(|s| s.screen == Some(crate::navi_screens::NaviScreen::Status));
    // Reduced motion (spec 3.2.1 M9): no flashing after a hit.
    let still = access.is_some_and(|a| a.reduced_motion);
    let short = view
        .damage
        .as_ref()
        .filter(|_| brief.is_some_and(|b| b.0))
        .map(DamageWidgetView::brief);
    let w = short.as_ref().or(view.damage.as_ref());
    // The room the navi's screen leaves (0 before its first layout: as
    // wide as needed).
    let room = room.map_or(0.0, |r| r.0);
    let layout = w.map(|w| widget_layout(w, room));
    let direction = |below: bool| {
        if below {
            FlexDirection::Column
        } else {
            FlexDirection::Row
        }
    };
    for mut n in &mut root {
        let want = if w.is_some() && open {
            Display::Flex
        } else {
            Display::None
        };
        if n.display != want {
            n.display = want;
        }
    }
    let Some((w, l)) = w.zip(layout) else { return };
    for mut n in &mut meters {
        if n.flex_direction != direction(l.meters_stacked) {
            n.flex_direction = direction(l.meters_stacked);
        }
    }
    for mut n in &mut top_row {
        if n.flex_direction != direction(l.groups_below) {
            n.flex_direction = direction(l.groups_below);
        }
        let align = if l.groups_below {
            AlignItems::FlexStart
        } else {
            AlignItems::Center
        };
        if n.align_items != align {
            n.align_items = align;
        }
    }
    for (p, bg, image, mut node) in &mut pieces {
        match *p {
            Piece::Rider => {
                if let Some(mut img) = image {
                    let c = match w.rider.status {
                        Status::Good => FINE,
                        s => status_color(s),
                    };
                    if img.color != c {
                        img.color = c;
                    }
                }
            }
            Piece::RiderFill | Piece::BikeFill => {
                let m = if *p == Piece::RiderFill {
                    &w.rider
                } else {
                    &w.bike
                };
                node.width = Val::Percent((m.shown.clamp(0.0, 1.0) * 100.0).max(2.0));
                if let Some(mut bg) = bg {
                    bg.0 = status_color(m.status);
                }
            }
            Piece::RiderBlock | Piece::BikeBlock => {
                let m = if *p == Piece::RiderBlock {
                    &w.rider
                } else {
                    &w.bike
                };
                if let Some(mut bg) = bg {
                    bg.0 = if m.flash > 0.0 && !still {
                        status_color(m.status.max(Status::Warning)).with_alpha(0.55 * m.flash)
                    } else {
                        Color::NONE
                    };
                }
            }
            Piece::Bike(l) => {
                let c = layer_color(w, l);
                if let Some(mut img) = image
                    && img.color != c
                {
                    img.color = c;
                }
            }
        }
    }
    let [
        rider_head,
        rider_word,
        bike_head,
        bike_word,
        labels,
        loss,
        _,
    ] = lines(w);
    let empty = String::new();
    let rider_word_below = self::rider_word(w, l.effect_below);
    for (line, mut text, mut colour) in &mut texts {
        let (want, c) = match line {
            Line::RiderHead => (&rider_head, Color::srgb(0.92, 0.92, 0.92)),
            Line::RiderWord => (
                if l.effect_below.is_some() {
                    &rider_word_below
                } else {
                    &rider_word
                },
                status_color(w.rider.status),
            ),
            Line::BikeHead => (&bike_head, Color::srgb(0.92, 0.92, 0.92)),
            Line::BikeWord => (&bike_word, status_color(w.bike.status)),
            Line::Labels => (&labels, Color::srgb(0.95, 0.85, 0.6)),
            Line::Loss => (&loss, status_color(Status::Serious)),
            // The parts line's text is in its spans.
            Line::Groups => (&empty, GROUP_FINE),
        };
        if text.0 != *want {
            text.0 = want.clone();
        }
        if colour.0 != c {
            colour.0 = c;
        }
    }
    for (span, mut text, mut colour) in &mut spans {
        let GroupSpan(i, icon) = *span;
        let (want, c) = match w.groups.get(i) {
            Some(g) if icon => (
                format!("{}{}", group_sep(i, l.groups_per_line), g.status.icon()),
                status_color(g.status),
            ),
            Some(g) => (format!(" {} {}", g.name, g.word), group_color(g, still)),
            None => (String::new(), GROUP_FINE),
        };
        if text.0 != want {
            text.0 = want;
        }
        if colour.0 != c {
            colour.0 = c;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::RideView;
    use ocw_sim::damage::Part;
    use ocw_world::Route;

    fn meter(pct: u32, word: &str, status: Status) -> MeterView {
        MeterView {
            shown: pct as f32 / 100.0,
            pct,
            word: word.into(),
            status,
            flash: 0.0,
        }
    }

    fn group(name: &'static str, word: &'static str, status: Status) -> PartGroupView {
        PartGroupView {
            name,
            word,
            status,
            flash: 0.0,
        }
    }

    pub(crate) fn fine_groups() -> Vec<PartGroupView> {
        ["Frame", "Wheels", "Tyres", "Chain", "Bars"]
            .into_iter()
            .map(|n| group(n, "ok", Status::Good))
            .collect()
    }

    fn widget() -> DamageWidgetView {
        let mut parts = [None; PARTS];
        parts[Part::RearWheel.index()] = Some(Status::Serious);
        let mut groups = fine_groups();
        groups[1] = group("Wheels", "damaged", Status::Serious);
        DamageWidgetView {
            rider: meter(62, "hurt", Status::Warning),
            bike: meter(71, "scratched", Status::Good),
            rider_effect: Some("−5 % power".into()),
            parts,
            groups,
            labels: vec!["rear wheel buckled: +25 % rolling resistance".into()],
            loss: Some("−12 % bike".into()),
            stop: None,
        }
    }

    /// A fresh rider on a fresh bike: what the widget shows with damage on
    /// before any hit.
    pub(crate) fn fresh() -> DamageWidgetView {
        DamageWidgetView {
            rider: meter(100, "fine", Status::Good),
            bike: meter(100, "fine", Status::Good),
            rider_effect: None,
            parts: [None; PARTS],
            groups: fine_groups(),
            labels: Vec::new(),
            loss: None,
            stop: None,
        }
    }

    /// After a bad crash: long words, four effects, the loss.
    pub(crate) fn hurt() -> DamageWidgetView {
        let mut v = fresh();
        v.rider.word = "badly injured".into();
        v.rider.status = Status::Critical;
        v.bike.word = "badly damaged".into();
        v.bike.status = Status::Serious;
        v.rider_effect = Some("at most 50 % power".into());
        for (g, w) in v
            .groups
            .iter_mut()
            .zip(["damaged", "damaged", "flat", "broken", "damaged"])
        {
            g.word = w;
        }
        v.labels = vec![
            "front puncture: max 15 km/h, stop to repair".into(),
            "rear wheel buckled: +38 % rolling resistance".into(),
            "chain broken: no drive until fixed".into(),
            "handlebar bent: steering −20 %".into(),
        ];
        v.loss = Some("−8 % rider, −12 % bike".into());
        v
    }

    /// The parts line as drawn: its spans in order.
    fn groups_drawn(app: &mut App) -> Vec<(String, Color)> {
        let w = app.world_mut();
        let mut q = w.query::<(&GroupSpan, &TextSpan, &TextColor)>();
        let mut v: Vec<_> = q.iter(w).map(|(g, t, c)| (*g, t.0.clone(), c.0)).collect();
        v.sort_by_key(|(g, _, _)| (g.0, !g.1));
        v.into_iter().map(|(_, t, c)| (t, c)).collect()
    }

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(RideView::new(Route::test_loop()))
            .add_plugins(DamageHudPlugin)
            .add_systems(Startup, |mut commands: Commands| {
                commands.spawn(Node::default()).with_children(spawn_widget);
            });
        app.update();
        app
    }

    fn display(app: &mut App) -> Display {
        let w = app.world_mut();
        w.query_filtered::<&Node, With<DamageWidget>>()
            .single(w)
            .unwrap()
            .display
    }

    fn text(app: &mut App, line: Line) -> (String, Color) {
        let w = app.world_mut();
        let mut q = w.query::<(&Line, &Text, &TextColor)>();
        let (_, t, c) = q.iter(w).find(|(l, _, _)| **l == line).unwrap();
        (t.0.clone(), c.0)
    }

    fn tint(app: &mut App, piece: Piece) -> Color {
        let w = app.world_mut();
        let mut q = w.query::<(&Piece, &ImageNode)>();
        q.iter(w).find(|(p, _)| **p == piece).unwrap().1.color
    }

    #[test]
    fn the_widget_shows_the_meters_words_icons_and_parts() {
        let mut app = app();
        assert_eq!(display(&mut app), Display::None, "damage off: hidden");
        app.world_mut().resource_mut::<RideView>().damage = Some(widget());
        app.update();
        assert_eq!(display(&mut app), Display::Flex);
        assert_eq!(text(&mut app, Line::RiderHead).0, "Rider 62 %");
        let (word, colour) = text(&mut app, Line::RiderWord);
        assert_eq!(
            word, "▲ hurt · −5 % power",
            "an icon and a word, never colour alone, and the effect"
        );
        assert_eq!(colour, status_color(Status::Warning));
        assert_eq!(text(&mut app, Line::BikeWord).0, "● scratched");
        assert_eq!(
            text(&mut app, Line::Labels).0,
            "rear wheel buckled: +25 % rolling resistance"
        );
        assert_eq!(text(&mut app, Line::Loss).0, "−12 % bike");
        // The parts line: every group with an icon and a word; the wheels
        // in their status colour.
        let drawn = groups_drawn(&mut app);
        let line: String = drawn.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(
            line,
            "● Frame ok   ◆ Wheels damaged   ● Tyres ok   ● Chain ok   ● Bars ok"
        );
        assert_eq!(drawn[2].1, status_color(Status::Serious), "wheels icon");
        assert_eq!(drawn[3].1, status_color(Status::Serious), "wheels word");
        assert_eq!(drawn[1].1, GROUP_FINE, "the frame is fine");
        // The rear wheel lights up on the bike icon, the rest stays grey.
        assert_eq!(
            tint(&mut app, Piece::Bike(BikeLayer::Part(Part::RearWheel))),
            status_color(Status::Serious)
        );
        for p in [Part::FrontWheel, Part::RearTyre, Part::Frame] {
            assert_eq!(
                tint(&mut app, Piece::Bike(BikeLayer::Part(p))),
                FINE,
                "{p:?}"
            );
        }
        assert_eq!(tint(&mut app, Piece::Rider), status_color(Status::Warning));
        // The bars follow the shown value.
        let w = app.world_mut();
        let mut q = w.query::<(&Piece, &Node)>();
        let fill = q.iter(w).find(|(p, _)| **p == Piece::RiderFill).unwrap().1;
        assert_eq!(fill.width, Val::Percent(62.0));
        // Damage off again: hidden.
        app.world_mut().resource_mut::<RideView>().damage = None;
        app.update();
        assert_eq!(display(&mut app), Display::None);
    }

    /// Since H2 the widget is on the navi's Status screen: shown there
    /// (damage on), hidden on every other screen and with the navi hidden
    /// – no collapsed block under the status line any more.
    #[test]
    fn the_widget_shows_on_the_status_screen_only() {
        use crate::navi_screens::{NaviScreen, NaviShown};
        let mut app = app();
        app.world_mut().resource_mut::<RideView>().damage = Some(fresh());
        for (screen, want) in [
            (Some(NaviScreen::Map), Display::None),
            (Some(NaviScreen::Ride), Display::None),
            (Some(NaviScreen::Status), Display::Flex),
            (None, Display::None),
        ] {
            app.insert_resource(NaviShown {
                screen,
                ..Default::default()
            });
            app.update();
            assert_eq!(display(&mut app), want, "{screen:?}");
        }
        app.insert_resource(NaviShown {
            screen: Some(NaviScreen::Status),
            ..Default::default()
        });
        app.world_mut().resource_mut::<RideView>().damage = None;
        app.update();
        assert_eq!(display(&mut app), Display::None, "damage off");
    }

    /// The user (2026-11-19): with damage on the widget is always there,
    /// also at 100 % before any hit – both meters, the words, a grey bike.
    #[test]
    fn the_widget_shows_at_100_percent() {
        let mut app = app();
        app.world_mut().resource_mut::<RideView>().damage = Some(fresh());
        app.update();
        assert_eq!(display(&mut app), Display::Flex);
        assert_eq!(text(&mut app, Line::RiderHead).0, "Rider 100 %");
        assert_eq!(text(&mut app, Line::BikeHead).0, "Bike 100 %");
        assert_eq!(text(&mut app, Line::BikeWord).0, "● fine");
        assert_eq!(text(&mut app, Line::RiderWord).0, "● fine", "no effect");
        assert_eq!(text(&mut app, Line::Labels).0, "");
        let line: String = groups_drawn(&mut app).into_iter().map(|(t, _)| t).collect();
        assert_eq!(
            line,
            "● Frame ok   ● Wheels ok   ● Tyres ok   ● Chain ok   ● Bars ok"
        );
        for l in BIKE_LAYERS {
            assert_eq!(tint(&mut app, Piece::Bike(l)), FINE, "{l:?}");
        }
    }

    /// Every part's light goes to its own layer of the new bike icon: a
    /// puncture lights the tyre (not the rim), a broken chain the
    /// drivetrain, a bent bar the cockpit, frame damage the frame – and
    /// the saddle never lights up.
    #[test]
    fn part_highlights_land_on_their_layers() {
        let mut app = app();
        for part in Part::ALL {
            let mut v = fresh();
            v.parts[part.index()] = Some(Status::Critical);
            app.world_mut().resource_mut::<RideView>().damage = Some(v);
            app.update();
            for l in BIKE_LAYERS {
                let want = if l == BikeLayer::Part(part) {
                    status_color(Status::Critical)
                } else {
                    FINE
                };
                assert_eq!(tint(&mut app, Piece::Bike(l)), want, "{part:?} → {l:?}");
            }
        }
        // Each part has exactly one layer.
        for part in Part::ALL {
            let w = app.world_mut();
            let mut q = w.query::<&Piece>();
            let n = q
                .iter(w)
                .filter(|p| **p == Piece::Bike(BikeLayer::Part(part)))
                .count();
            assert_eq!(n, 1, "{part:?}");
        }
    }

    #[test]
    fn a_hit_flashes_the_block_and_a_stop_is_listed_first() {
        let mut app = app();
        let mut v = widget();
        v.bike.flash = 1.0;
        v.stop = Some("Mending the puncture: 28 s".into());
        app.world_mut().resource_mut::<RideView>().damage = Some(v);
        app.update();
        let w = app.world_mut();
        let mut q = w.query::<(&Piece, &BackgroundColor)>();
        let block = q.iter(w).find(|(p, _)| **p == Piece::BikeBlock).unwrap().1;
        assert!(block.0.alpha() > 0.4, "the bike icon flashes");
        let calm = q.iter(w).find(|(p, _)| **p == Piece::RiderBlock).unwrap().1;
        assert_eq!(calm.0, Color::NONE);
        assert_eq!(
            text(&mut app, Line::Labels).0,
            "Mending the puncture: 28 s\nrear wheel buckled: +25 % rolling resistance"
        );
    }

    /// The hit group flashes towards white (the short highlight), and not
    /// with reduced motion.
    #[test]
    fn a_hit_group_flashes() {
        let mut app = app();
        let mut v = widget();
        v.groups[1].flash = 1.0;
        app.world_mut().resource_mut::<RideView>().damage = Some(v.clone());
        app.update();
        let lit = groups_drawn(&mut app)[3].1.to_srgba();
        assert!(lit.red > 0.99 && lit.green > 0.99, "{lit:?}");
        v.groups[1].flash = 0.0;
        app.world_mut().resource_mut::<RideView>().damage = Some(v);
        app.update();
        assert_eq!(groups_drawn(&mut app)[3].1, status_color(Status::Serious));
    }

    /// With an asset store the icons get their images: one for the rider,
    /// one per bike layer.
    #[test]
    fn the_icons_get_their_images() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>()
            .insert_resource(RideView::new(Route::test_loop()))
            .add_plugins(DamageHudPlugin)
            .add_systems(Startup, |mut commands: Commands| {
                commands.spawn(Node::default()).with_children(spawn_widget);
            });
        app.update();
        let w = app.world_mut();
        let mut q = w.query::<(&Piece, &ImageNode)>();
        let handles: Vec<Handle<Image>> = q.iter(w).map(|(_, i)| i.image.clone()).collect();
        assert_eq!(handles.len(), 1 + BIKE_LAYERS.len());
        let images = w.resource::<Assets<Image>>();
        for h in &handles {
            assert!(images.get(h).is_some());
        }
        let size = images.get(&handles[0]).unwrap().size();
        assert_eq!(
            size,
            (RIDER_ICON * damage_icon::ICON_SCALE as f32).as_uvec2()
        );
    }

    #[test]
    fn the_widget_texts_are_in_the_ui_font() {
        for s in [
            Status::Good,
            Status::Warning,
            Status::Serious,
            Status::Critical,
        ] {
            assert!(crate::font::covers(s.icon()), "{s:?}");
        }
        assert!(crate::font::covers("−12 % bike, −8 % rider"));
        assert!(crate::font::covers(
            "● Frame ok   ◆ Wheels damaged · −5 % power"
        ));
    }

    /// The widget's layout: everything side by side in a wide panel; the
    /// parts line under the meters, then wrapped (3 + 2), when it does not
    /// fit beside them; the meters stacked in a very narrow panel.
    #[test]
    fn the_widget_stacks_in_a_narrow_panel() {
        let wide = widget_layout(&fresh(), 1000.0);
        assert!(!wide.meters_stacked && !wide.groups_below && wide.size.x < 1000.0);
        assert_eq!(wide.groups_per_line, GROUPS);
        // Small: one row of about 60 px.
        assert!(wide.size.y < 70.0, "{wide:?}");
        let middle = widget_layout(&fresh(), 600.0);
        assert!(!middle.meters_stacked && middle.groups_below, "{middle:?}");
        assert!(middle.size.x <= 600.0 && middle.size.y > wide.size.y);
        let narrow = widget_layout(&widget(), 380.0);
        assert!(narrow.groups_below && narrow.size.x <= 380.0, "{narrow:?}");
        assert_eq!(narrow.groups_per_line, 3, "{narrow:?}");
        let tiny = widget_layout(&widget(), 250.0);
        assert!(tiny.meters_stacked, "{tiny:?}");
        let hurt = widget_layout(&widget(), 1000.0);
        assert!(hurt.size.y > wide.size.y, "the effect lines: {hurt:?}");
        assert_eq!(
            widget_layout(&widget(), 0.0),
            hurt_unbounded(),
            "unknown room"
        );
    }

    /// A narrow room puts the rider's effect under the word: the meter
    /// stays inside (the navi's Status screen on a phone).
    #[test]
    fn a_narrow_room_puts_the_effect_under_the_word() {
        let wide = widget_layout(&hurt(), 1000.0);
        assert_eq!(wide.effect_below, None);
        let room = crate::navi_map::STATUS_W_COMPACT - 10.0;
        let narrow = widget_layout(&hurt(), room);
        assert!(narrow.effect_below.is_some(), "{narrow:?}");
        // The rider's meter fits (the notes wrap: [`wrapped_height`]).
        let word = rider_word(&hurt(), narrow.effect_below);
        assert!(word.contains('\n'));
        let longest = word.lines().map(|l| l.chars().count()).max().unwrap() as f32;
        let meter = 2.0 * BLOCK_PAD
            + RIDER_ICON.x * ICON_SHOWN
            + ICON_GAP
            + (longest * TEXT_FONT * 0.6).max(BAR_W);
        assert!(meter <= room - 2.0 * WIDGET_PAD, "{meter} in {room}");
    }

    fn hurt_unbounded() -> WidgetLayout {
        widget_layout(&widget(), f32::MAX)
    }

    /// The nodes follow the layout: the top row puts the parts line under
    /// the meters, the meters' row stacks them, the parts line wraps.
    #[test]
    fn the_nodes_follow_the_layout() {
        let mut app = app();
        app.world_mut()
            .insert_resource(WidgetRoom(620.0 - 2.0 * crate::hud::PANEL_PAD));
        app.world_mut().resource_mut::<RideView>().damage = Some(widget());
        app.update();
        let dirs = |app: &mut App| {
            let w = app.world_mut();
            let top = w
                .query_filtered::<&Node, With<TopRow>>()
                .single(w)
                .unwrap()
                .flex_direction;
            let meters = w
                .query_filtered::<&Node, With<Meters>>()
                .single(w)
                .unwrap()
                .flex_direction;
            (top, meters)
        };
        assert_eq!(dirs(&mut app), (FlexDirection::Column, FlexDirection::Row));
        app.world_mut().resource_mut::<WidgetRoom>().0 = 300.0 - 2.0 * crate::hud::PANEL_PAD;
        app.update();
        assert_eq!(
            dirs(&mut app),
            (FlexDirection::Column, FlexDirection::Column)
        );
        let line: String = groups_drawn(&mut app).into_iter().map(|(t, _)| t).collect();
        assert!(line.contains('\n'), "wrapped: {line}");
        app.world_mut().resource_mut::<WidgetRoom>().0 = 1400.0 - 2.0 * crate::hud::PANEL_PAD;
        app.update();
        assert_eq!(dirs(&mut app), (FlexDirection::Row, FlexDirection::Row));
    }
}
