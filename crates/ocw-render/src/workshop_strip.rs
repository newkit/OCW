//! The glue of the workshop's swipeable tile row (spec 14 Phase 4, 4G
//! *A row that swipes*; the pure model is [`crate::tile_strip`]): a
//! finger or the mouse pressed on the row drags it, the wheel or a
//! trackpad scrolls it, the keys' and the pad's focus is scrolled into
//! view, and the row's [`ScrollPosition`] follows. The raw touches and
//! the mouse are read here (before the picking): the row is rebuilt when
//! the focus changes, so a drag is kept in a resource, not on its nodes.
//!
//! While a press on the row is held, the tiles under the finger do not
//! take the hover's preview; the release of a swipe chooses no tile
//! ([`TileStripState::blocks_tap`]), and the scene's own gestures (turning
//! the rider, a swipe through the bikes, the wheel's zoom) leave it alone
//! ([`TileStripState::owns_input`]).

use bevy::input::mouse::{AccumulatedMouseScroll, MouseScrollUnit};
use bevy::input::touch::{TouchInput, TouchPhase};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use crate::tile_strip::{Strip, TAP_SLOP_PX, TileScroll, WHEEL_LINE_PX};
use crate::workshop::WorkshopView;

/// The row node that scrolls (its children are the tiles).
#[derive(Component)]
pub struct TileStripNode;

/// A dot under the row: tile `i`, lit while it is in view.
#[derive(Component)]
pub struct StripDot(pub usize);

/// What presses the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StripPointer {
    Mouse,
    Touch(u64),
}

/// The row's scroll and the press on it.
#[derive(Resource, Debug)]
pub struct TileStripState {
    pub scroll: TileScroll,
    /// The picker the offset belongs to (title, tiles): another one
    /// starts at its focus.
    picker: Option<(String, usize)>,
    focus: Option<usize>,
    pointer: Option<StripPointer>,
    /// The row had the pointer this frame (pressed, held, released or
    /// wheeled over it).
    owned: bool,
    last_touch: f64,
    /// The row's physical px → its scroll position's logical px.
    inverse_scale: f32,
}

impl Default for TileStripState {
    fn default() -> Self {
        Self {
            scroll: TileScroll::default(),
            picker: None,
            focus: None,
            pointer: None,
            owned: false,
            last_touch: f64::NEG_INFINITY,
            inverse_scale: 1.0,
        }
    }
}

impl TileStripState {
    /// A row that has the pointer (the apps' tests of the scene's input).
    pub fn owning() -> Self {
        Self {
            owned: true,
            ..default()
        }
    }

    /// The row has the pointer this frame: the scene's own gestures and
    /// the wheel's zoom are not the scene's.
    pub fn owns_input(&self) -> bool {
        self.owned
    }

    /// A press on the row is held: no hover previews under the finger.
    pub fn blocks_hover(&self) -> bool {
        self.scroll.pressed()
    }

    /// The gesture is a swipe: its release chooses no tile.
    pub fn blocks_tap(&self) -> bool {
        self.scroll.swiped()
    }

    /// The scroll position a rebuilt row of picker `title` with `tiles`
    /// tiles starts at (logical px): the kept offset, or the start for
    /// another picker.
    pub fn spawn_offset(&self, title: &str, tiles: usize) -> f32 {
        match &self.picker {
            Some((t, n)) if t == title && *n == tiles => {
                self.scroll.offset.max(0.0) * self.inverse_scale
            }
            _ => 0.0,
        }
    }
}

/// The row node: its size, place, scroll and tiles.
type RowQuery<'w, 's> = Query<
    'w,
    's,
    (
        &'static ComputedNode,
        &'static UiGlobalTransform,
        &'static mut ScrollPosition,
        &'static Children,
    ),
    With<TileStripNode>,
>;
/// The row's tiles: their size and place.
type TileQuery<'w, 's> =
    Query<'w, 's, (&'static ComputedNode, &'static UiGlobalTransform), Without<TileStripNode>>;
/// The dots under the row.
type DotQuery<'w, 's> = Query<'w, 's, (&'static StripDot, &'static mut BackgroundColor)>;

/// The pointer on the row, its scroll and its dots (PreUpdate, before the
/// picking).
#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
pub fn tile_strip_input(
    time: Res<Time>,
    mut touches: MessageReader<TouchInput>,
    buttons: Option<Res<ButtonInput<MouseButton>>>,
    wheel: Option<Res<AccumulatedMouseScroll>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    (safe, ui_scale): (
        Option<Res<crate::safe_area::SafeArea>>,
        Option<Res<UiScale>>,
    ),
    view: Res<WorkshopView>,
    mut state: ResMut<TileStripState>,
    (mut rows, tiles, mut dots): (RowQuery, TileQuery, DotQuery),
) {
    let now = time.elapsed_secs_f64();
    let dt = time.delta_secs();
    let touch_events: Vec<TouchInput> = touches.read().cloned().collect();
    let st = &mut *state;
    st.owned = st.pointer.is_some();
    if touch_events.iter().any(|t| t.phase == TouchPhase::Started) {
        st.last_touch = now;
    }
    let Some(p) = view.picker.as_ref().filter(|_| view.open) else {
        *st = TileStripState {
            last_touch: st.last_touch,
            inverse_scale: st.inverse_scale,
            ..default()
        };
        return;
    };
    let (Ok(w), Ok((node, at, mut pos, children))) = (windows.single(), rows.single_mut()) else {
        // No row (a grid that fits, a list): nothing to scroll.
        st.pointer = None;
        st.scroll = TileScroll::default();
        st.picker = None;
        return;
    };
    let size = node.size();
    let ends: Vec<(f32, f32)> = children
        .iter()
        .filter_map(|c| tiles.get(c).ok())
        .map(|(n, t)| (t.translation.x, n.size().x))
        .collect();
    if size.x <= 0.0 || ends.is_empty() || ends[0].1 <= 0.0 {
        return; // not laid out yet
    }
    let strip = Strip {
        viewport: size.x,
        tile: ends[0].1,
        pitch: if ends.len() > 1 {
            ends[1].0 - ends[0].0
        } else {
            ends[0].1
        },
        count: ends.len(),
    };
    st.inverse_scale = node.inverse_scale_factor;
    // The row's physical px → the window's logical px (where the touches
    // and the cursor are): through the UI's own scale – not the window's
    // scale factor, which a capped pixel ratio leaves different from the
    // UI's (the workshop app in a phone's browser).
    let k = (node.inverse_scale_factor * ui_scale.as_deref().map_or(1.0, |u| u.0)).max(1e-3);
    let s = 1.0 / k;
    let offset = crate::safe_area::ui_offset(Some(w), safe.as_deref());
    let centre = at.translation * k + offset;
    let half = size * k / 2.0;
    let inside = |q: Vec2| (q - centre).abs().cmple(half).all();
    // Another picker: its focus in view at once.
    let key = (p.title.clone(), p.rows.len());
    if st.picker.as_ref() != Some(&key) {
        st.picker = Some(key);
        st.focus = Some(p.focus);
        st.pointer = None;
        st.scroll.jump_to(p.focus, &strip);
    }
    let slop = TAP_SLOP_PX * s;
    for t in &touch_events {
        let x = t.position.x * s;
        let mine = st.pointer == Some(StripPointer::Touch(t.id));
        match t.phase {
            TouchPhase::Started => {
                if st.pointer.is_none() && strip.scrolls() && inside(t.position) {
                    st.pointer = Some(StripPointer::Touch(t.id));
                    st.scroll.press(x, now);
                    st.owned = true;
                }
            }
            TouchPhase::Moved if mine => st.scroll.drag(x, now, &strip, slop),
            TouchPhase::Ended if mine => {
                st.scroll.drag(x, now, &strip, slop);
                st.scroll.release(now, &strip);
                st.pointer = None;
                st.owned = true;
            }
            TouchPhase::Canceled if mine => {
                st.scroll.cancel(&strip);
                st.pointer = None;
                st.owned = true;
            }
            _ => {}
        }
    }
    // The mouse (not a phone's emulated one just after a touch).
    let cursor = w.cursor_position();
    let mouse = now - st.last_touch > 0.5;
    if let Some(b) = buttons.as_deref().filter(|_| mouse) {
        let left = MouseButton::Left;
        if st.pointer.is_none()
            && b.just_pressed(left)
            && strip.scrolls()
            && let Some(c) = cursor.filter(|c| inside(*c))
        {
            st.pointer = Some(StripPointer::Mouse);
            st.scroll.press(c.x * s, now);
            st.owned = true;
        }
        if st.pointer == Some(StripPointer::Mouse) {
            if let Some(c) = cursor {
                st.scroll.drag(c.x * s, now, &strip, slop);
            }
            if !b.pressed(left) {
                st.scroll.release(now, &strip);
                st.pointer = None;
                st.owned = true;
            }
        }
        // The wheel or a trackpad over the row scrolls it (down / right:
        // on to the later tiles).
        if let (Some(m), true) = (wheel.as_deref(), cursor.is_some_and(inside))
            && strip.scrolls()
        {
            let d = match m.unit {
                MouseScrollUnit::Line => (m.delta.x + m.delta.y) * WHEEL_LINE_PX,
                MouseScrollUnit::Pixel => m.delta.x + m.delta.y,
            };
            if d != 0.0 {
                st.scroll.wheel(-d * s, &strip);
                st.owned = true;
            }
        }
    }
    // The keys' or the pad's focus: scrolled into view (not a hover's or
    // a tap's under the pointer – the pointer is already there).
    let on_swatches = p.swatches.as_ref().is_some_and(|s| s.focused);
    if st.focus != Some(p.focus) {
        st.focus = Some(p.focus);
        let hovering = mouse && cursor.is_some_and(inside);
        if st.pointer.is_none() && !hovering && !on_swatches {
            st.scroll.reveal(p.focus, &strip);
        }
    }
    st.scroll.tick(dt, &strip);
    let want = st.scroll.offset.max(0.0) * node.inverse_scale_factor;
    if (pos.x - want).abs() > 0.01 {
        pos.x = want;
    }
    for (d, mut bg) in &mut dots {
        let seen = strip.visible(st.scroll.offset, d.0);
        let c = Color::srgba(1.0, 1.0, 1.0, 0.22 + 0.68 * seen);
        if bg.0 != c {
            bg.0 = c;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workshop::{PickerRowView, PickerView, WorkshopPointer, WorkshopPointerEvent};
    use bevy::ui::UiGlobalTransform;

    /// The app with the row's glue only: a 390 × 844 window (scale 1), a
    /// row of 300 px at the window's x 40 … 340, y 600 … 760 with six
    /// tiles of 90 px every 100 px, the tiles' tap observers as the panel
    /// spawns them.
    fn app() -> (App, Vec<Entity>) {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(16),
            ))
            .add_message::<TouchInput>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<TileStripState>()
            .init_resource::<WorkshopPointer>()
            .add_systems(PreUpdate, tile_strip_input);
        let mut window = Window::default();
        window.resolution.set(390.0, 844.0);
        app.world_mut().spawn((window, PrimaryWindow));
        let mut view = WorkshopView {
            open: true,
            ..Default::default()
        };
        view.picker = Some(PickerView {
            title: "Helmet – your kit".into(),
            rows: (0..6)
                .map(|i| PickerRowView {
                    left: format!("Helmet {i}"),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        });
        app.insert_resource(view);
        let tiles: Vec<Entity> = (0..6)
            .map(|i| {
                let n = ComputedNode {
                    size: Vec2::new(90.0, 160.0),
                    inverse_scale_factor: 1.0,
                    ..Default::default()
                };
                let x = 40.0 + 45.0 + 100.0 * i as f32;
                let e = app
                    .world_mut()
                    .spawn((n, UiGlobalTransform::from_translation(Vec2::new(x, 680.0))))
                    .id();
                // The tile's observers as the panel adds them.
                crate::workshop::observe_tile(&mut app.world_mut().commands().entity(e), i);
                app.world_mut().flush();
                e
            })
            .collect();
        let row = ComputedNode {
            size: Vec2::new(300.0, 160.0),
            inverse_scale_factor: 1.0,
            ..Default::default()
        };
        app.world_mut()
            .spawn((
                row,
                UiGlobalTransform::from_translation(Vec2::new(190.0, 680.0)),
                ScrollPosition::default(),
                TileStripNode,
            ))
            .add_children(&tiles);
        app.update();
        (app, tiles)
    }

    fn touch(app: &mut App, phase: TouchPhase, x: f32) {
        app.world_mut().write_message(TouchInput {
            phase,
            position: Vec2::new(x, 680.0),
            window: Entity::PLACEHOLDER,
            force: None,
            id: 3,
        });
        app.update();
    }

    /// The picking's events on tile `i` as a finger makes them (over at
    /// the press, the click at the release).
    fn pointer(app: &mut App, tile: Entity, click: bool) {
        use bevy::picking::events::{Pointer, PointerClick, PointerOver};
        use bevy::picking::pointer::{Location, PointerButton, PointerId};
        let pointer = Pointer::new(
            PointerId::Touch(3),
            Location {
                target: bevy::camera::NormalizedRenderTarget::None {
                    width: 390,
                    height: 844,
                },
                position: Vec2::ZERO,
            },
        );
        let hit = bevy::picking::backend::HitData::new(Entity::PLACEHOLDER, 0.0, None, None);
        if click {
            app.world_mut().trigger(PointerClick {
                entity: tile,
                pointer,
                button: PointerButton::Primary,
                hit,
                duration: std::time::Duration::from_millis(100),
                count: 1,
            });
        } else {
            app.world_mut().trigger(PointerOver {
                entity: tile,
                pointer,
                hit,
            });
        }
        app.world_mut().flush();
    }

    fn scroll(app: &App) -> f32 {
        let mut q = app.world().try_query::<&ScrollPosition>().unwrap();
        q.single(app.world()).unwrap().x
    }

    fn events(app: &mut App) -> Vec<WorkshopPointerEvent> {
        std::mem::take(&mut app.world_mut().resource_mut::<WorkshopPointer>().0)
    }

    /// Spec 11.4.3 T4 at the row's glue: a finger dragged across the
    /// tiles scrolls the row, previews nothing on the way and chooses
    /// nothing when it lifts on a tile; a tap chooses the tile under it.
    #[test]
    fn a_touch_drag_scrolls_and_does_not_choose_a_tap_chooses() {
        let (mut app, tiles) = app();
        assert_eq!(scroll(&app), 0.0);
        // Press on the third tile and drag 150 px to the left, slowly.
        touch(&mut app, TouchPhase::Started, 290.0);
        assert!(app.world().resource::<TileStripState>().owns_input());
        pointer(&mut app, tiles[2], false);
        for k in 1..=15 {
            touch(&mut app, TouchPhase::Moved, 290.0 - 10.0 * k as f32);
            pointer(&mut app, tiles[3], false);
        }
        assert!((scroll(&app) - 150.0).abs() < 1.0, "{}", scroll(&app));
        for _ in 0..10 {
            app.update(); // held still
        }
        touch(&mut app, TouchPhase::Ended, 140.0);
        // The picking's click on the tile under the lifted finger.
        pointer(&mut app, tiles[3], true);
        assert!(
            events(&mut app).is_empty(),
            "a swipe neither previews nor chooses"
        );
        for _ in 0..60 {
            app.update();
        }
        // Snapped to a whole tile (the third at the left edge).
        assert!((scroll(&app) - 200.0).abs() < 1.0, "{}", scroll(&app));
        // A tap on the fourth tile (now at x 140 … 230) chooses it.
        touch(&mut app, TouchPhase::Started, 180.0);
        pointer(&mut app, tiles[3], false);
        touch(&mut app, TouchPhase::Ended, 183.0);
        pointer(&mut app, tiles[3], true);
        assert_eq!(events(&mut app), vec![WorkshopPointerEvent::RowClick(3)]);
        assert!((scroll(&app) - 200.0).abs() < 1.0, "a tap does not scroll");
    }

    /// The keys' focus on a tile out of view scrolls it in; the wheel over
    /// the row scrolls it.
    #[test]
    fn the_focus_is_scrolled_into_view_and_the_wheel_scrolls() {
        let (mut app, _) = app();
        app.world_mut()
            .resource_mut::<WorkshopView>()
            .picker
            .as_mut()
            .unwrap()
            .focus = 5;
        for _ in 0..60 {
            app.update();
        }
        // The last tile at the right edge: 5 × 100 + 90 − 300.
        assert!((scroll(&app) - 290.0).abs() < 1.0, "{}", scroll(&app));
        app.insert_resource(AccumulatedMouseScroll {
            unit: MouseScrollUnit::Pixel,
            delta: Vec2::new(0.0, 100.0),
        });
        let mut q = app
            .world_mut()
            .query_filtered::<&mut Window, With<PrimaryWindow>>();
        q.single_mut(app.world_mut())
            .unwrap()
            .set_cursor_position(Some(Vec2::new(200.0, 680.0)));
        app.update();
        assert!((scroll(&app) - 190.0).abs() < 1.0, "{}", scroll(&app));
        assert!(app.world().resource::<TileStripState>().owns_input());
    }
}
