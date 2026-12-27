//! What lies beside the start room's narrow panel (spec 3.2.8 *Built
//! alike*): the companion ([`MenuCompanion`]: the card of the focused row,
//! or the list a card is from) and the targets over the room's things
//! ([`MenuThing`]). Both are for the pointer only: keys and gamepad have the
//! page's rows.

use bevy::prelude::*;

use crate::menu::*;

/// The space between two panels (vh).
pub(crate) const GAP_VH: f32 = 2.0;

/// The companion's panel (tests).
#[derive(Component)]
pub struct CompanionPanel;
/// A thing's target (tests).
#[derive(Component)]
pub struct ThingTarget;

/// Whether a window of this shape has room for a companion.
pub fn fits(aspect: f32) -> bool {
    aspect >= COMPANION_MIN_ASPECT
}

type Shown = (Option<MenuCompanion>, Vec<MenuThing>, Vec<MenuSpot>);

#[allow(clippy::too_many_arguments)] // a Bevy system
pub(crate) fn draw(
    mut commands: Commands,
    view: Res<MenuView>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    safe: Option<Res<crate::safe_area::SafeArea>>,
    root: Query<Entity, With<MenuRoot>>,
    mut shown: Local<Shown>,
    mut there: Local<Vec<Entity>>,
    mut cache: Local<crate::room_icons::RowImages>,
    mut images: ResMut<Assets<Image>>,
) {
    let wide = windows.single().is_ok_and(|w| {
        let size = crate::safe_area::ui_area(w, safe.as_deref()).1;
        fits(size.x / size.y.max(1.0))
    });
    let companion = view.companion.as_ref().filter(|_| view.open && wide);
    let things: &[MenuThing] = if view.open { &view.things } else { &[] };
    let spots: &[MenuSpot] = if view.open { &view.spots } else { &[] };
    if shown.0.as_ref() == companion && shown.1 == things && shown.2 == spots {
        return;
    }
    let Ok(root) = root.single() else { return };
    for e in there.drain(..) {
        commands.entity(e).despawn();
    }
    *shown = (companion.cloned(), things.to_vec(), spots.to_vec());
    if let Some(c) = companion {
        let e = spawn_companion(&mut commands, c, &mut cache, &mut images);
        if c.left {
            commands.entity(root).insert_children(0, &[e]);
        } else {
            commands.entity(root).add_child(e);
        }
        there.push(e);
    }
    let places = things
        .iter()
        .map(|t| (t.rect, false, MenuPointerEvent::Click(t.item)))
        .chain(
            (spots.iter().enumerate()).map(|(i, s)| (s.rect, s.ring, MenuPointerEvent::Spot(i))),
        );
    for (rect, ring, what) in places {
        let [l, top, r, b] = rect.map(|v| v.clamp(0.0, 1.0) * 100.0);
        let mut e = commands.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: percent(l),
                top: percent(top),
                width: percent(r - l),
                height: percent(b - top),
                border: UiRect::all(vh(if ring { 0.5 } else { 0.0 })),
                border_radius: BorderRadius::all(vh(0.6)),
                ..default()
            },
            Beside { what, layer: 0 },
            ThingTarget,
        ));
        if ring {
            e.insert(BorderColor::all(FOCUS));
        }
        let e = e.id();
        target(&mut commands, e, what);
        // Under the panels.
        commands.entity(root).insert_children(0, &[e]);
        there.push(e);
    }
}

/// A click on `e` is `what`; the mouse over it moves the focus to its item.
fn target(commands: &mut Commands, e: Entity, what: MenuPointerEvent) {
    commands
        .entity(e)
        .observe(
            move |mut click: On<PointerClick>, mut pointer: ResMut<MenuPointer>| {
                if click.button == PointerButton::Primary {
                    click.propagate(false);
                    pointer.0.push(what);
                }
            },
        )
        .observe(
            move |_: On<PointerOver>, mut pointer: ResMut<MenuPointer>| {
                if let MenuPointerEvent::Click(i) = what {
                    pointer.0.push(MenuPointerEvent::Hover(i));
                }
            },
        );
}

fn spawn_companion(
    commands: &mut Commands,
    c: &MenuCompanion,
    cache: &mut crate::room_icons::RowImages,
    images: &mut Assets<Image>,
) -> Entity {
    let margin = if c.left {
        UiRect::right(vh(GAP_VH))
    } else {
        UiRect::left(vh(GAP_VH))
    };
    let panel = commands
        .spawn((
            Node {
                width: vh(ROOM_LIST_WIDTH_VH),
                max_height: vh(PANEL_MAX_VH),
                flex_shrink: 0.0,
                margin,
                padding: UiRect::axes(vh(LIST_PANEL_PAD_VH), vh(PANEL_PAD_Y_VH)),
                flex_direction: FlexDirection::Column,
                row_gap: vh(PANEL_GAP_VH),
                border: UiRect::all(vh(PANEL_BORDER_VH)),
                border_radius: BorderRadius::all(vh(1.5)),
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(PANEL),
            BorderColor::all(Color::srgba(1.0, 1.0, 1.0, 0.25)),
            CompanionPanel,
        ))
        .id();
    commands.entity(panel).with_children(|p| {
        p.spawn((
            Text::new(c.title.clone()),
            crate::font::heading(bevy::text::FontSize::Vh(LIST_TITLE_VH)),
            TextColor(TEXT),
        ));
        let text = c.text.join("\n");
        for (s, colour) in [(&c.status, FOCUS), (&text, DIM)] {
            if !s.is_empty() {
                p.spawn((Text::new(s.clone()), font(LIST_HINT_VH), TextColor(colour)));
            }
        }
    });
    if let Some(i) = c.click {
        let what = MenuPointerEvent::Click(i);
        commands.entity(panel).insert(Beside { what, layer: 1 });
        target(commands, panel, what);
    }
    if c.rows.is_empty() {
        return panel;
    }
    let list = commands
        .spawn((
            Node {
                flex_direction: FlexDirection::Column,
                row_gap: vh(LIST_GAP_VH),
                ..default()
            },
            ChildOf(panel),
        ))
        .id();
    for (i, r) in c.rows.iter().enumerate() {
        let row = commands
            .spawn((list_row_node(), ChildOf(list)))
            .with_children(|x| list_row(x, &r.label, &r.row, cache, images))
            .id();
        if r.current {
            // The room the card is of: gold, but thinner than the focus.
            commands
                .entity(row)
                .insert(BackgroundColor(ROW_FOCUSED.with_alpha(0.14)));
        }
        // (The rows of a card's preview are the card's: a click opens it.)
        if c.click.is_none() {
            let what = MenuPointerEvent::Beside(i);
            commands.entity(row).insert(Beside { what, layer: 2 });
            target(commands, row, what);
        }
    }
    panel
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(size: (u32, u32)) -> App {
        let mut app = App::new();
        app.init_resource::<MenuView>()
            .init_resource::<MenuPointer>()
            .insert_resource(Assets::<Image>::default())
            .add_systems(Update, draw);
        app.world_mut().spawn((
            Window {
                resolution: bevy::window::WindowResolution::new(size.0, size.1),
                ..default()
            },
            bevy::window::PrimaryWindow,
        ));
        app.world_mut().spawn((Node::default(), MenuRoot));
        app
    }

    fn count<T: Component>(app: &mut App) -> usize {
        app.world_mut()
            .query_filtered::<(), With<T>>()
            .iter(app.world())
            .count()
    }

    /// The card beside the list only in a wide window; the room's things in
    /// every one, and both gone with the page.
    #[test]
    fn the_companion_needs_a_wide_window() {
        for (size, there) in [
            ((1920, 1080), 1),
            ((1680, 1050), 1),
            ((1440, 1080), 0),
            ((600, 900), 0),
        ] {
            let mut app = app(size);
            *app.world_mut().resource_mut::<MenuView>() = MenuView {
                open: true,
                companion: Some(MenuCompanion {
                    title: "Tuesday ride".into(),
                    rows: vec![CompanionRow::default(); 3],
                    ..default()
                }),
                things: vec![MenuThing {
                    rect: [0.5, 0.2, 0.7, 0.5],
                    item: 2,
                }],
                ..default()
            };
            app.update();
            app.update();
            assert_eq!(count::<CompanionPanel>(&mut app), there, "{size:?}");
            assert_eq!(count::<ThingTarget>(&mut app), 1, "{size:?}");
            app.world_mut().resource_mut::<MenuView>().open = false;
            app.update();
            assert_eq!(count::<CompanionPanel>(&mut app), 0);
            assert_eq!(count::<ThingTarget>(&mut app), 0);
        }
    }
}
