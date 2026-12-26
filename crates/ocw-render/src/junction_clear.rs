//! Nothing covers the choice at a junction (spec 2.2.1 *The junction choice
//! is never covered*): while the fan of arrows shows, every other part of
//! the HUD that would touch it – its whole box is the arrows' tap area –
//! is not drawn, and comes back when the choice is over.
//!
//! No part is listed here. After each frame's layout every visible UI node
//! is looked at, whoever spawned it and wherever it stands, so a new HUD
//! part keeps clear without anybody thinking of it. Parts with a better
//! place to go (the fan beside the elevation profile, the navi's slim bar,
//! the voice notices) still move there by their own rules; what is left
//! over goes for these seconds.
//!
//! Three things stay: the choice's own nodes ([`JunctionPart`]), what the
//! rider opened on purpose over the ride ([`OpenedOverRide`]: the menu; the
//! console is no UI node and hangs at the top), and a screen of its own – a
//! root that paints the whole window (the start cover). Over the open menu
//! a line at the lower edge says which way the ride takes ([`strip_text`]).
//!
//! The browser page's HTML lies over the canvas and cannot be seen from
//! here: it gets the box ([`JunctionBox`]) and clears it by the same rule
//! (`apps/web/web/ocw-junction.js`).

use bevy::camera::visibility::VisibilitySystems;
use bevy::ecs::entity::EntityHashSet;
use bevy::prelude::*;
use bevy::ui::UiSystems;

use crate::menu::InputContext;

/// Belongs to the junction choice: the fan's root and the line under the
/// open menu.
#[derive(Component)]
pub struct JunctionPart;

/// A root the rider opens on purpose over the ride; it may lie over the
/// junction choice, which then says what it hides ([`strip_text`]).
#[derive(Component)]
pub struct OpenedOverRide;

/// The junction choice on the window while it shows (logical px): the fan
/// (`fan`, its tap area) with the exit keys above it (`rect`), and how many
/// HUD elements make way for it.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Default)]
pub struct JunctionBox {
    pub rect: Option<Rect>,
    pub fan: Option<Rect>,
    pub aside: usize,
}

/// The HUD elements hidden for the junction choice now (the topmost node
/// of each).
#[derive(Resource, Debug, Default)]
pub struct MadeWay(EntityHashSet);

impl MadeWay {
    pub fn contains(&self, e: Entity) -> bool {
        self.0.contains(&e)
    }
}

/// The set of [`clear_the_choice`]: after it the frame's UI is final.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct JunctionClearSet;

pub(crate) fn plugin(app: &mut App) {
    app.init_resource::<JunctionBox>()
        .init_resource::<MadeWay>()
        .add_systems(
            PostUpdate,
            clear_the_choice
                .in_set(JunctionClearSet)
                .after(UiSystems::PostLayout)
                .after(VisibilitySystems::VisibilityPropagate),
        );
}

/// Boxes that share less than this (UI px) only stand side by side.
const TOUCH_PX: f32 = 0.5;
/// A root this large (share of the UI area, both ways) is a screen of its
/// own if it paints, else a frame around the HUD's parts.
const SCREEN_SHARE: f32 = 0.98;
/// A transparent box at most this large (share of the UI area, both ways)
/// holds the parts of one element (a chevron's two bars), a larger one is
/// a column or row of several.
const GROUP_SHARE: f32 = 0.35;

/// What the rules read of a UI node.
type NodeData = (
    Entity,
    &'static ComputedNode,
    &'static UiGlobalTransform,
    Option<&'static BackgroundColor>,
    Option<&'static BorderColor>,
    Option<&'static Text>,
    Has<ImageNode>,
    Has<MaterialNode<crate::navi_map::NaviMapMaterial>>,
    Option<&'static ComputedUiTargetCamera>,
);

/// The node's box (physical px, a turned one's bounding box).
fn bounds(c: &ComputedNode, t: &UiGlobalTransform) -> Rect {
    let m = t.matrix2;
    let half = c.size() * 0.5;
    let half = (m.x_axis * half.x).abs() + (m.y_axis * half.y).abs();
    Rect::from_center_half_size(t.translation, half)
}

/// Whether the node itself draws something (its children aside).
fn paints(
    c: &ComputedNode,
    background: Option<&BackgroundColor>,
    border: Option<&BorderColor>,
    text: Option<&Text>,
    picture: bool,
) -> bool {
    let b = c.border;
    let edge = b.min_inset.max_element().max(b.max_inset.max_element()) > 0.0;
    picture
        || text.is_some_and(|t| !t.0.is_empty())
        || background.is_some_and(|c| c.0.alpha() > 0.0)
        || (edge
            && border.is_some_and(|c| {
                [c.top, c.right, c.bottom, c.left]
                    .iter()
                    .any(|c| c.alpha() > 0.0)
            }))
}

fn touch(a: Rect, b: Rect, slack: f32) -> bool {
    let i = a.intersect(b);
    i.width() > slack && i.height() > slack
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system
fn clear_the_choice(
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    safe: Option<Res<crate::safe_area::SafeArea>>,
    scale: Option<Res<UiScale>>,
    context: Option<Res<InputContext>>,
    fan: Query<Entity, With<crate::junction::Overlay>>,
    keep: Query<(), Or<(With<JunctionPart>, With<OpenedOverRide>)>>,
    nodes: Query<NodeData>,
    parents: Query<&ChildOf>,
    children: Query<&Children>,
    wanted: Query<&Visibility>,
    mut drawn: Query<&mut InheritedVisibility>,
    mut made_way: ResMut<MadeWay>,
    mut out: ResMut<JunctionBox>,
) {
    // Whether the app wants the node drawn, whatever this system did to it.
    let shown = |e: Entity| {
        for e in std::iter::once(e).chain(parents.iter_ancestors(e)) {
            match wanted.get(e) {
                Ok(Visibility::Hidden) => return false,
                Ok(Visibility::Visible) => return true,
                _ => {}
            }
        }
        true
    };
    let in_ride = context.is_none_or(|c| {
        matches!(
            *c,
            InputContext::Ride | InputContext::Menu | InputContext::Console
        )
    });
    let window = windows.single().ok();
    let area = window.map(|w| crate::safe_area::ui_area(w, safe.as_deref()));
    let mut now = EntityHashSet::default();
    let (mut rect, mut fan_rect) = (None, None);
    let fan = fan.single().ok().filter(|f| in_ride && shown(*f));
    if let (Some(fan), Some((off, size))) = (fan, area)
        && let Ok((_, c, t, .., camera)) = nodes.get(fan)
        && !c.is_empty()
    {
        let on = |c: Option<&ComputedUiTargetCamera>| c.and_then(ComputedUiTargetCamera::get);
        let window = on(camera);
        // The fan and what it draws outside its box (the exit keys).
        let mut keep_out = bounds(c, t);
        for e in children.iter_descendants(fan) {
            if let Ok((_, c, t, _, _, Some(text), ..)) = nodes.get(e)
                && !text.0.is_empty()
                && !c.is_empty()
                && shown(e)
            {
                keep_out = keep_out.union(bounds(c, t));
            }
        }
        let logical = c.inverse_scale_factor() * scale.map_or(1.0, |s| s.0);
        let on_window = |r: Rect| Rect::from_corners(r.min * logical + off, r.max * logical + off);
        rect = Some(on_window(keep_out));
        fan_rect = Some(on_window(bounds(c, t)));
        let whole = size / logical;
        let share = |c: &ComputedNode| (c.size() / whole).min_element();
        let slack = TOUCH_PX / c.inverse_scale_factor();
        for (e, c, t, background, border, text, image, map, camera) in &nodes {
            // (Another camera's UI: the VR computer's screen.)
            let screen =
                |e: Entity, c: &ComputedNode| share(c) >= SCREEN_SHARE && !parents.contains(e);
            if c.is_empty()
                || on(camera) != window
                || screen(e, c)
                || !touch(bounds(c, t), keep_out, slack)
                || !paints(c, background, border, text, image || map)
                || !shown(e)
            {
                continue;
            }
            // The whole element: the outermost box that paints, or holds
            // the parts together.
            let mut element = e;
            let mut stays = keep.contains(e);
            for a in parents.iter_ancestors(e) {
                stays |= keep.contains(a);
                let Ok((_, c, _, background, border, text, image, map, _)) = nodes.get(a) else {
                    break;
                };
                let paints = paints(c, background, border, text, image || map);
                if screen(a, c) {
                    // Inside a screen of its own.
                    stays |= paints;
                } else if paints || (c.size() / whole).max_element() <= GROUP_SHARE {
                    element = a;
                }
            }
            if !stays {
                now.insert(element);
            }
        }
    }
    // Back to what the app wants, then the new ones off. (An element that
    // stays off is written again: a change of its own may have shown it.)
    // `None`: off, whatever its own visibility says.
    let mut stack: Vec<(Entity, Option<bool>)> = made_way
        .0
        .iter()
        .filter(|e| !now.contains(*e))
        .map(|e| (*e, Some(shown(*e))))
        .collect();
    stack.extend(now.iter().map(|e| (*e, None)));
    while let Some((e, on)) = stack.pop() {
        let Ok(mut v) = drawn.get_mut(e) else {
            continue;
        };
        v.set_if_neq(if on == Some(true) {
            InheritedVisibility::VISIBLE
        } else {
            InheritedVisibility::HIDDEN
        });
        for c in children.get(e).into_iter().flatten() {
            let on = match on {
                None => None,
                // (Handled by its own entry.)
                Some(_) if now.contains(c) => continue,
                Some(parent) => Some(match wanted.get(*c) {
                    Ok(Visibility::Hidden) => false,
                    Ok(Visibility::Visible) => true,
                    _ => parent,
                }),
            };
            stack.push((*c, on));
        }
    }
    let new = JunctionBox {
        rect,
        fan: fan_rect,
        aside: now.len(),
    };
    out.set_if_neq(new);
    if made_way.0 != now {
        made_way.0 = now;
    }
}

/// The line at the lower edge while the open menu lies over the choice.
pub fn strip_text(j: &crate::JunctionView, units: crate::hud::Units) -> String {
    let line = crate::junction::label(j, units);
    if j.locked {
        line
    } else {
        format!("{line}  \u{2013}  close the menu to choose")
    }
}

/// The line's node.
#[derive(Component)]
pub(crate) struct Strip;

#[derive(Component)]
pub(crate) struct StripText;

pub(crate) fn spawn_strip(mut commands: Commands) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(0),
                bottom: px(1),
                justify_content: JustifyContent::Center,
                display: Display::None,
                ..default()
            },
            // Over the menu (100).
            GlobalZIndex(102),
            Pickable::IGNORE,
            JunctionPart,
            Strip,
        ))
        .with_children(|row| {
            row.spawn((
                Node {
                    padding: UiRect::axes(px(10), px(1)),
                    border_radius: BorderRadius::all(px(5)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.85)),
                Pickable::IGNORE,
            ))
            .with_child((
                Text::new(""),
                TextFont {
                    font_size: 14.0.into(),
                    ..default()
                },
                TextColor(Color::srgb(1.0, 0.9, 0.25)),
                StripText,
                Pickable::IGNORE,
            ));
        });
}

pub(crate) fn update_strip(
    view: Res<crate::RideView>,
    menu: Option<Res<crate::menu::MenuView>>,
    context: Option<Res<InputContext>>,
    hud: Option<Res<crate::hud::ShowHud>>,
    units: Option<Res<crate::hud::Units>>,
    mut row: Query<&mut Node, With<Strip>>,
    mut text: Query<&mut Text, With<StripText>>,
) {
    let over = menu.is_some_and(|m| m.open)
        && hud.is_none_or(|h| h.0)
        && context.is_none_or(|c| matches!(*c, InputContext::Menu | InputContext::Console));
    let line = view
        .junction
        .as_ref()
        .filter(|_| over)
        .map(|j| strip_text(j, units.map_or_else(Default::default, |u| *u)));
    let d = if line.is_some() {
        Display::Flex
    } else {
        Display::None
    };
    for mut n in &mut row {
        if n.display != d {
            n.display = d;
        }
    }
    if let (Some(line), Ok(mut t)) = (line, text.single_mut())
        && t.0 != line
    {
        t.0 = line;
    }
}
