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
        app.add_systems(
            First,
            fix_pointer_positions.before(bevy::ecs::message::MessageUpdateSystems),
        );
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
    mut written: Local<Option<Vec2>>,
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
        *written = None;
        return;
    }
    // The window's cursor: winit's device pixels, once per move.
    if let Some(p) = w.physical_cursor_position()
        && *written != Some(p)
    {
        let fixed = p * k;
        // Without change detection: winit would move the OS cursor to it,
        // which a browser refuses – Firefox logged "could not set cursor
        // position" for every mouse move (the user's log of 2026-12-14).
        w.bypass_change_detection()
            .set_physical_cursor_position(Some(DVec2::new(f64::from(fixed.x), f64::from(fixed.y))));
        *written = Some(fixed);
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
}
