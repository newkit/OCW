//! Touch and pointer positions while the canvas draws at a capped pixel
//! ratio (spec 14 Phase 10, 10G *Pixel ratio*; found by the phone test of
//! 2026-12-02 at 390 × 844 and 3×).
//!
//! The quality presets cap the canvas' pixel ratio with Bevy's
//! `scale_factor_override` where the browser reports
//! `devicePixelContentBoxSize` (Chromium, Firefox: an Android phone at
//! *Low* draws at 1×). winit reports touches and the cursor in the device's
//! pixels (CSS px × `devicePixelRatio`), and Bevy turns them into logical
//! px with the *overridden* factor – every touch and click landed at
//! `devicePixelRatio / cap` times its place (3× on that phone): taps on a
//! marker, a list row or a button hit something else or nothing.
//! [`fix_pointer_positions`] puts them back into the window's logical px
//! (CSS px) before anything reads them: the touch and cursor messages of
//! the frame and the window's cursor. WebKit has no such cap (the page
//! caps `devicePixelRatio` itself there), so the factor is 1 and nothing
//! changes.
//!
//! The mouse's motion without the canvas' keyboard focus (the user's
//! Firefox report of 2026-12-16: menu rows that did not light up under the
//! mouse, a camera that did not turn): winit sends the browser's
//! `pointermove` as the mouse's motion (`DeviceEvent::MouseMotion`, Bevy's
//! [`AccumulatedMouseMotion`]) only while the canvas has the focus – after
//! a click into the page log, a page field or another window the menu's
//! hover (it waits for motion, so rows appearing under a resting pointer do
//! not take the focus) and the camera's orbit got none.
//! [`motion_from_cursor`] fills the frame's motion from the cursor's own
//! moves over the canvas (`CursorMoved`, sent with or without the focus)
//! when winit sent none.

use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::input::touch::TouchInput;
use bevy::math::DVec2;
use bevy::prelude::*;
use bevy::window::{CursorMoved, PrimaryWindow, WindowEvent};

/// The factor from Bevy's touch / cursor positions to logical px: the
/// overridden scale factor over winit's (1 without an override).
pub fn factor(scale_factor: f32, base_scale_factor: f32) -> f32 {
    if scale_factor > 0.0 && base_scale_factor > 0.0 {
        scale_factor / base_scale_factor
    } else {
        1.0
    }
}

pub struct PointerScalePlugin;

impl Plugin for PointerScalePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RawCursor>()
            .add_systems(
                First,
                fix_pointer_positions.before(bevy::ecs::message::MessageUpdateSystems),
            )
            .add_systems(PostUpdate, restore_raw_cursor)
            .add_systems(
                PreUpdate,
                motion_from_cursor.after(bevy::input::InputSystems),
            );
    }
}

/// The frame's mouse motion from the cursor's moves when winit sent no
/// motion (the canvas without the keyboard focus; see the module's doc).
/// The cursor's deltas are CSS px here (after [`fix_pointer_positions`]);
/// winit's motion is in device px, so they are scaled by the device's
/// pixel ratio (the orbit and the unicorn keep their speed). A captured
/// pointer (the unicorn's flight) has no cursor moves: nothing changes
/// there.
pub fn motion_from_cursor(
    windows: Query<&Window, With<PrimaryWindow>>,
    mut cursors: MessageReader<CursorMoved>,
    motion: Option<ResMut<AccumulatedMouseMotion>>,
) {
    let sum: Vec2 = cursors.read().filter_map(|c| c.delta).sum();
    let Some(mut motion) = motion else { return };
    if motion.delta != Vec2::ZERO || sum == Vec2::ZERO {
        return;
    }
    let ratio = windows
        .single()
        .map_or(1.0, |w| w.resolution.base_scale_factor());
    motion.delta = sum * ratio;
}

/// winit's own cursor position (device px) while the window shows the
/// fixed one for the frame's readers ([`fix_pointer_positions`]); put back
/// at the frame's end ([`restore_raw_cursor`]).
#[derive(Resource, Default)]
pub struct RawCursor(Option<DVec2>);

/// Puts winit's cursor position back into the window at the end of the
/// frame (after every reader, before bevy_winit's `changed_windows` in
/// `Last`): bevy_winit compares the window with its copy from the last
/// winit event and moves the OS cursor to any other position – which a
/// browser refuses, so Firefox logged "could not set cursor position: the
/// requested operation is not supported by Winit" for every mouse move
/// (about 10 a second; the user's logs of 2026-12-14 and 2026-12-16). The
/// mouse move itself marks the window changed that frame, so leaving
/// change detection out of the rewrite was not enough.
pub fn restore_raw_cursor(
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    mut raw: ResMut<RawCursor>,
) {
    let Some(p) = raw.0.take() else { return };
    if let Ok(mut w) = windows.single_mut() {
        w.bypass_change_detection()
            .set_physical_cursor_position(Some(p));
    }
}

/// Rewrites the messages of `M` that arrived since `seen` last looked
/// with `fix` (the frame before's, read already, are dropped a frame
/// early), and moves `seen` past the rewritten ones.
fn rewrite_new<M: Message + Clone>(
    m: &mut Messages<M>,
    seen: &mut bevy::ecs::message::MessageCursor<M>,
    fix: impl Fn(&mut M),
) {
    if seen.read(m).len() == 0 {
        return;
    }
    let _old: Vec<M> = m.update_drain().collect();
    let new: Vec<M> = m.update_drain().collect();
    for mut e in new {
        fix(&mut e);
        m.write(e);
    }
    // Not again: these are ours.
    seen.read(m).count();
}

/// Rescales the frame's touch and cursor positions and the window's cursor
/// by [`factor`] (only while the pixel ratio is overridden).
pub fn fix_pointer_positions(
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    touches: Option<ResMut<Messages<TouchInput>>>,
    cursors: Option<ResMut<Messages<CursorMoved>>>,
    events: Option<ResMut<Messages<WindowEvent>>>,
    mut raw: ResMut<RawCursor>,
    mut seen: Local<(
        bevy::ecs::message::MessageCursor<TouchInput>,
        bevy::ecs::message::MessageCursor<CursorMoved>,
        bevy::ecs::message::MessageCursor<WindowEvent>,
    )>,
) {
    let Ok(mut w) = windows.single_mut() else {
        return;
    };
    let k = factor(
        w.resolution.scale_factor(),
        w.resolution.base_scale_factor(),
    );
    if (k - 1.0).abs() < 1e-4 {
        return;
    }
    // The window's cursor: winit's device pixels, for this frame's readers
    // only – [`restore_raw_cursor`] puts winit's back at the frame's end,
    // so bevy_winit never sees a position to move the OS cursor to.
    if let Some(p) = w.physical_cursor_position() {
        let fixed = p * k;
        w.bypass_change_detection()
            .set_physical_cursor_position(Some(DVec2::new(f64::from(fixed.x), f64::from(fixed.y))));
        raw.0 = Some(DVec2::new(f64::from(p.x), f64::from(p.y)));
    }
    if let Some(mut m) = touches {
        rewrite_new(&mut m, &mut seen.0, |t| t.position *= k);
    }
    if let Some(mut m) = cursors {
        rewrite_new(&mut m, &mut seen.1, |c| {
            c.position *= k;
            c.delta = c.delta.map(|d| d * k);
        });
    }
    if let Some(mut m) = events {
        rewrite_new(&mut m, &mut seen.2, |e| match e {
            WindowEvent::TouchInput(t) => t.position *= k,
            WindowEvent::CursorMoved(c) => {
                c.position *= k;
                c.delta = c.delta.map(|d| d * k);
            }
            _ => {}
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::input::touch::TouchPhase;

    #[derive(Resource, Default)]
    struct Seen(Vec<Vec2>, Vec<Vec2>);

    fn read(
        mut t: MessageReader<TouchInput>,
        mut e: MessageReader<WindowEvent>,
        mut seen: ResMut<Seen>,
    ) {
        seen.0.extend(t.read().map(|t| t.position));
        seen.1.extend(e.read().filter_map(|e| match e {
            WindowEvent::TouchInput(t) => Some(t.position),
            _ => None,
        }));
    }

    /// 3× device, the canvas capped at 1×: a touch Bevy reports at 3× its
    /// place reaches the readers at its place, once; without an override
    /// nothing changes.
    #[test]
    fn touches_come_back_to_the_window_s_logical_px() {
        assert_eq!(factor(1.0, 3.0), 1.0 / 3.0);
        assert_eq!(factor(3.0, 3.0), 1.0);
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_message::<TouchInput>()
            .add_message::<CursorMoved>()
            .add_message::<WindowEvent>()
            .init_resource::<Seen>()
            .add_systems(PreUpdate, read)
            .add_plugins(PointerScalePlugin);
        let mut window = Window::default();
        window.resolution.set_scale_factor(3.0);
        window.resolution.set_scale_factor_override(Some(1.0));
        let win = app.world_mut().spawn((window, PrimaryWindow)).id();
        let touch = |x: f32, y: f32| TouchInput {
            phase: TouchPhase::Started,
            position: Vec2::new(x, y),
            window: win,
            force: None,
            id: 1,
        };
        app.update();
        app.world_mut().write_message(touch(416.0, 1262.0));
        app.world_mut()
            .write_message(WindowEvent::TouchInput(touch(416.0, 1262.0)));
        app.update();
        app.update();
        let seen = app.world().resource::<Seen>();
        let want = Vec2::new(416.0 / 3.0, 1262.0 / 3.0);
        assert_eq!(seen.0.len(), 1, "once: {:?}", seen.0);
        assert!(seen.0[0].distance(want) < 0.01, "{:?}", seen.0);
        assert!(
            seen.1.len() == 1 && seen.1[0].distance(want) < 0.01,
            "{:?}",
            seen.1
        );
        // No override: untouched.
        app.world_mut()
            .get_mut::<Window>(win)
            .unwrap()
            .resolution
            .set_scale_factor_override(None);
        app.world_mut().write_message(touch(100.0, 200.0));
        app.update();
        let seen = app.world().resource::<Seen>();
        assert_eq!(seen.0.last(), Some(&Vec2::new(100.0, 200.0)));
    }

    #[derive(Resource, Default)]
    struct Cursors(Vec<Option<Vec2>>);

    fn read_cursor(w: Query<&Window, With<PrimaryWindow>>, mut seen: ResMut<Cursors>) {
        seen.0
            .push(w.single().ok().and_then(Window::physical_cursor_position));
    }

    /// Firefox, the canvas capped at 1× on a 3× screen, the mouse moving
    /// (the user's log of 2026-12-16: "could not set cursor position" ten
    /// times a second): the frame's readers see the cursor in logical px,
    /// and at the frame's end the window holds winit's own position again –
    /// what bevy_winit's copy has, so it never tries to move the browser's
    /// cursor (which winit refuses on the web), in every frame of a move.
    #[test]
    fn the_cursor_fix_never_asks_winit_to_move_the_cursor() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_message::<TouchInput>()
            .add_message::<CursorMoved>()
            .add_message::<WindowEvent>()
            .init_resource::<Cursors>()
            .add_systems(Update, read_cursor)
            .add_plugins(PointerScalePlugin);
        let mut window = Window::default();
        window.resolution.set_scale_factor(3.0);
        window.resolution.set_scale_factor_override(Some(1.0));
        let win = app.world_mut().spawn((window, PrimaryWindow)).id();
        for (i, x) in [300.0, 330.0, 360.0, 360.0].into_iter().enumerate() {
            // What winit's CursorMoved writes (and bevy_winit copies): the
            // device px, the window marked changed.
            let raw = DVec2::new(x, 600.0);
            app.world_mut()
                .get_mut::<Window>(win)
                .unwrap()
                .set_physical_cursor_position(Some(raw));
            app.update();
            let seen = app.world().resource::<Cursors>().0[i].unwrap();
            assert!(
                seen.distance(Vec2::new(x as f32 / 3.0, 200.0)) < 0.01,
                "frame {i}: the readers see logical px, {seen}"
            );
            let after = app
                .world()
                .get::<Window>(win)
                .unwrap()
                .physical_cursor_position();
            assert_eq!(
                after,
                Some(raw.as_vec2()),
                "frame {i}: bevy_winit's copy and the window agree, no cursor move"
            );
        }
    }
}
