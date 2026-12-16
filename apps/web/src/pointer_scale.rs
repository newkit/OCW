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
//! Fixed 2026-12-16 (the user's Firefox at 1.25 on Low: rows below and to
//! the right of a line could not be hovered or clicked, the rest lit a row
//! above the pointer): in Bevy 0.20 the override need not shrink the
//! canvas – Firefox keeps its drawing buffer at the device's pixels, so the
//! window's logical px are device px and winit's positions divided by the
//! override were already right; rescaling them by `cap / devicePixelRatio`
//! put the pointer at 0.8 × its place. The factor now comes from the
//! canvas as laid out ([`CanvasCss`]): the window's physical width over
//! the device's pixels of the canvas' CSS width ([`factor_for_canvas`]) –
//! 1 where the canvas kept the device's pixels (Firefox), `cap /
//! devicePixelRatio` where it shrank to the cap.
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

/// The factor from Bevy's positions to logical px with the canvas' own
/// size: its physical width over the device's pixels of its CSS width
/// (`css_width` × `base_scale_factor`); within 1 % of 1 it is 1 (rounded
/// pixel sizes).
pub fn factor_for_canvas(physical_width: u32, base_scale_factor: f32, css_width: f32) -> f32 {
    if physical_width == 0 || base_scale_factor <= 0.0 || css_width < 1.0 {
        return 1.0;
    }
    let k = physical_width as f32 / (base_scale_factor * css_width);
    if (k - 1.0).abs() < 0.01 { 1.0 } else { k }
}

/// The canvas' size in CSS px as the page lays it out (read from the page
/// every frame on the web; `None`: unknown – the override's own factor,
/// [`factor`], is used).
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct CanvasCss(pub Option<Vec2>);

/// This frame's factor (1 without a correction), for the motion.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct PointerFactor(pub f32);

impl Default for PointerFactor {
    fn default() -> Self {
        Self(1.0)
    }
}

/// CSS px per logical px of the window (1 where unknown or within 1 %).
/// Wherever it is not 1, [`fix_pointer_positions`] rescales the pointer.
pub fn css_per_logical(window: Option<&Window>, css: Option<Vec2>) -> f32 {
    match (window, css) {
        (Some(w), Some(c)) if w.width() >= 1.0 && c.x >= 1.0 => {
            let s = c.x / w.width();
            if (s - 1.0).abs() < 0.01 { 1.0 } else { s }
        }
        _ => 1.0,
    }
}

/// Reads the canvas' CSS size from the page.
#[cfg(target_arch = "wasm32")]
fn read_canvas_css(mut css: ResMut<CanvasCss>) {
    let size = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.query_selector(crate::CANVAS_ID).ok().flatten())
        .map(|c| Vec2::new(c.client_width() as f32, c.client_height() as f32))
        .filter(|s| s.x >= 1.0 && s.y >= 1.0);
    if css.0 != size {
        css.0 = size;
    }
}

pub struct PointerScalePlugin;

impl Plugin for PointerScalePlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<CursorMoved>()
            .add_message::<bevy::window::CursorLeft>()
            .init_resource::<RawCursor>()
            .init_resource::<CanvasCss>()
            .init_resource::<PointerFactor>()
            .add_systems(
                First,
                fix_pointer_positions.before(bevy::ecs::message::MessageUpdateSystems),
            )
            .add_systems(PostUpdate, restore_raw_cursor)
            .add_systems(
                PreUpdate,
                motion_from_cursor.after(bevy::input::InputSystems),
            );
        #[cfg(target_arch = "wasm32")]
        app.add_systems(First, read_canvas_css.before(fix_pointer_positions));
    }
}

/// The frame's mouse motion from the cursor's moves when winit sent no
/// motion (the canvas without the keyboard focus; see the module's doc).
/// The cursor's deltas are logical px here (after [`fix_pointer_positions`]);
/// winit's motion is in device px, so they are scaled back to those (the
/// orbit and the unicorn keep their speed). A captured
/// pointer (the unicorn's flight) has no cursor moves: nothing changes
/// there.
pub fn motion_from_cursor(
    windows: Query<&Window, With<PrimaryWindow>>,
    mut cursors: MessageReader<CursorMoved>,
    motion: Option<ResMut<AccumulatedMouseMotion>>,
    k: Res<PointerFactor>,
    mut left: MessageReader<bevy::window::CursorLeft>,
    mut last: Local<Option<Vec2>>,
) {
    if left.read().count() > 0 {
        *last = None;
    }
    // From the positions (bevy_winit's own delta is none where winit's
    // position lies past a canvas smaller than the device's pixels).
    let mut sum = Vec2::ZERO;
    for c in cursors.read() {
        if let Some(l) = *last {
            sum += c.position - l;
        }
        *last = Some(c.position);
    }
    let Some(mut motion) = motion else { return };
    if motion.delta != Vec2::ZERO || sum == Vec2::ZERO {
        return;
    }
    let ratio = windows
        .single()
        .map_or(1.0, |w| w.resolution.scale_factor())
        / k.0.max(1e-3);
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
/// with `fix`, and moves `seen` past the rewritten ones. The messages
/// written before (rewritten already and read in their frame) are dropped:
/// Bevy swaps the buffers only after a fixed step, so a frame's buffer can
/// still hold the previous frame's – rewriting those again scaled them
/// twice and sent them once more (fixed 2026-12-16: with the canvas shrunk
/// to the cap a stale pointer at 0.64 × its place reached the menu).
fn rewrite_new<M: Message + Clone>(
    m: &mut Messages<M>,
    seen: &mut bevy::ecs::message::MessageCursor<M>,
    fix: impl Fn(&mut M),
) {
    let n = seen.read(m).len();
    if n == 0 {
        return;
    }
    let mut all: Vec<M> = m.update_drain().collect();
    all.extend(m.update_drain());
    let skip = all.len().saturating_sub(n);
    for mut e in all.into_iter().skip(skip) {
        fix(&mut e);
        m.write(e);
    }
    // Not again: these are ours.
    seen.read(m).count();
}

/// Rescales the frame's touch and cursor positions and the window's cursor
/// by [`factor`] (only while the pixel ratio is overridden).
#[allow(clippy::too_many_arguments)] // a Bevy system
pub fn fix_pointer_positions(
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    touches: Option<ResMut<Messages<TouchInput>>>,
    cursors: Option<ResMut<Messages<CursorMoved>>>,
    events: Option<ResMut<Messages<WindowEvent>>>,
    mut raw: ResMut<RawCursor>,
    css: Res<CanvasCss>,
    mut applied: ResMut<PointerFactor>,
    mut last_raw: Local<Option<DVec2>>,
    mut seen: Local<(
        bevy::ecs::message::MessageCursor<TouchInput>,
        bevy::ecs::message::MessageCursor<CursorMoved>,
        bevy::ecs::message::MessageCursor<WindowEvent>,
    )>,
) {
    let Ok(mut w) = windows.single_mut() else {
        return;
    };
    // From the canvas wherever its CSS size is known (also without an
    // override: Chromium with an emulated pixel ratio sized the canvas at
    // CSS px), else from the override.
    let k = match css.0 {
        Some(c) => factor_for_canvas(
            w.resolution.physical_width(),
            w.resolution.base_scale_factor(),
            c.x,
        ),
        None => factor(
            w.resolution.scale_factor(),
            w.resolution.base_scale_factor(),
        ),
    };
    if applied.0 != k {
        applied.0 = k;
    }
    if (k - 1.0).abs() < 1e-4 {
        return;
    }
    if let Some(mut m) = touches {
        rewrite_new(&mut m, &mut seen.0, |t| t.position *= k);
    }
    // The frame's last cursor move as winit gave it (Bevy's position, ×
    // the factor it divided by below: device px), or `Some(None)` when the
    // pointer left the canvas last.
    let last_move = std::cell::Cell::new(None::<Option<Vec2>>);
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
                last_move.set(Some(Some(c.position)));
                c.position *= k;
                c.delta = c.delta.map(|d| d * k);
            }
            WindowEvent::CursorLeft(_) => last_move.set(Some(None)),
            _ => {}
        });
    }
    // The window's cursor: winit's device pixels, for this frame's readers
    // only – [`restore_raw_cursor`] puts winit's back at the frame's end,
    // so bevy_winit never sees a position to move the OS cursor to (it
    // compares the window's position with its copy, so the window's own
    // value is kept where it has one). With the canvas shrunk below the
    // device's pixels winit's position can lie past the window's physical
    // size, where the window reports none: then it comes from the frame's
    // move or the last one seen.
    let sf = f64::from(w.resolution.scale_factor());
    let winit = match last_move.get() {
        Some(None) => None,
        moved => w
            .physical_cursor_position()
            .map(Vec2::as_dvec2)
            .or(match moved {
                Some(Some(p)) => Some(p.as_dvec2() * sf),
                _ => *last_raw,
            }),
    };
    *last_raw = winit;
    if let Some(p) = winit {
        w.bypass_change_detection()
            .set_physical_cursor_position(Some(p * f64::from(k)));
        raw.0 = Some(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::input::touch::TouchPhase;

    /// The factor from the canvas as laid out: Firefox keeps the device's
    /// pixels under a capped preset (1: Bevy's positions are right),
    /// Chromium shrinks the canvas to the cap (cap / ratio); rounded pixel
    /// sizes and unknown sizes give 1.
    #[test]
    fn the_factor_comes_from_the_canvas_size() {
        assert_eq!(factor_for_canvas(2509, 1.25, 2007.0), 1.0);
        assert_eq!(factor_for_canvas(2400, 1.5, 1600.0), 1.0);
        assert!((factor_for_canvas(2007, 1.25, 2007.0) - 0.8).abs() < 1e-6);
        assert!((factor_for_canvas(390, 3.0, 390.0) - 1.0 / 3.0).abs() < 1e-6);
        assert_eq!(factor_for_canvas(0, 1.25, 2007.0), 1.0);
        assert_eq!(factor_for_canvas(2509, 1.25, 0.0), 1.0);
        // The page's boxes: logical px → CSS px (Firefox at Low: the
        // window 1600 logical px wide in a 1280 CSS px canvas).
        let mut w = Window::default();
        w.resolution.set_physical_resolution(1600, 951);
        w.resolution.set_scale_factor(1.25);
        w.resolution.set_scale_factor_override(Some(1.0));
        assert!((css_per_logical(Some(&w), Some(Vec2::new(1280.0, 761.0))) - 0.8).abs() < 1e-6);
        w.resolution.set_scale_factor_override(None);
        assert_eq!(
            css_per_logical(Some(&w), Some(Vec2::new(1280.0, 761.0))),
            1.0
        );
        assert_eq!(css_per_logical(Some(&w), None), 1.0);
    }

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
