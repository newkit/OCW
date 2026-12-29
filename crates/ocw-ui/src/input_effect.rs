//! The input → effect table (spec 11.4.3 T2): what every bindable action
//! (`ocw_client::bindings::Action`) must do through each input device
//! (keyboard, gamepad, touch) in each app's ride glue (the desktop's
//! `connection.rs` / `input.rs` and its systems, the browser's
//! `plugin.rs`). The rows themselves – press, run frames, check the
//! effect on the in-memory server and back in the client's view – are in
//! each app's `input_effect` test module; this module is the part both
//! share: which cells an app must have ([`cells`], [`missing`]: the table
//! fails when an action has no row), how a row presses its action on a
//! pad ([`pad_press`]) or by touch ([`touch_control`]), and the input
//! helpers (keys and pad buttons pressed between frames, as the apps'
//! other glue tests do – no `bevy::input::InputPlugin`, whose `PreUpdate`
//! would clear them first; touches through Bevy's own touch system).

use bevy::input::touch::{TouchInput, TouchPhase, Touches, touch_screen_input_system};
use bevy::prelude::*;
use ocw_client::bindings::{ACTIONS, Action};

/// The input device of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Via {
    Key,
    Pad,
    Touch,
}

/// The app glue a row runs through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Glue {
    Desktop,
    Browser,
}

/// Whether the app has the action at all (the browser leaves out the
/// desktop's only ones: video, fullscreen, restart – spec 3.2.5).
pub fn offered(a: Action, glue: Glue) -> bool {
    glue == Glue::Desktop || !a.def().desktop_only
}

/// How a pad row presses its action.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PadPress {
    /// The action's default button.
    Button(GamepadButton),
    /// No default button: the row binds this free one first (`bind --pad
    /// ID LB`, as Settings → Controls → Input mapping does) and presses it.
    Bound(GamepadButton),
    /// The fixed left stick, held at this X (steering).
    StickX(f32),
    /// The fixed left trigger, pulled (stop).
    LeftTrigger,
    /// The button held this many frames (Select held 1 s: mute voices,
    /// spec 3.2.6 Q3).
    Hold(GamepadButton, usize),
}

/// The pad input of each action's row. Exhaustive: a new action does not
/// compile until it has one.
pub fn pad_press(a: Action) -> PadPress {
    let bound = |name: &str| match crate::bindings::pad_button(name) {
        Some(b) => PadPress::Button(b),
        // Select held for 1 s (55 frames of 20 ms).
        None if name == ocw_client::bindings::HOLD_SELECT => {
            PadPress::Hold(GamepadButton::Select, 55)
        }
        // LB tapped (3 frames of 20 ms).
        None if name == ocw_client::bindings::TAP_LB => {
            PadPress::Hold(GamepadButton::LeftTrigger, 3)
        }
        None => PadPress::Bound(GamepadButton::LeftTrigger),
    };
    match a {
        Action::SteerLeft => PadPress::StickX(-1.0),
        Action::SteerRight => PadPress::StickX(1.0),
        Action::Stop => PadPress::LeftTrigger,
        Action::Faster
        | Action::Autodrive
        | Action::Wild
        | Action::UTurn
        | Action::Rejoin
        | Action::ExitLeft
        | Action::ExitRight
        | Action::Camera
        | Action::Photo
        | Action::Video
        | Action::Fullscreen
        | Action::Restart
        | Action::GodMode
        | Action::Strava
        | Action::MuteMic
        | Action::MuteVoices
        | Action::EchoTest
        | Action::Map
        | Action::MapZoom
        | Action::RiderPowerUp
        | Action::RiderPowerDown => bound(a.def().pad),
    }
}

/// The on-screen touch control of an action (spec 3.2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchControl {
    /// A tap in the top quarter of the screen (the faster zone).
    TopZone,
    /// A tap in the bottom quarter (the slower zone; at 0 W a stop).
    BottomZone,
    /// A finger held on the left / right half between the zones.
    LeftHalf,
    RightHalf,
    /// A tap on the junction fan's left / right arrow.
    FanLeft,
    FanRight,
    /// Two fingers tapped twice (the camera's reset, spec 3.2.6 Q4).
    TwoFingerDoubleTap,
    /// A tap on the navi (its next screen, spec 3.2 H2).
    Navi,
}

/// The touch control of each action, or why it has none (its way on a
/// touch screen is the menu – walked by T6 – or it has no use there).
/// Exhaustive: a new action does not compile until it says.
pub fn touch_control(a: Action) -> Result<TouchControl, &'static str> {
    match a {
        Action::Faster => Ok(TouchControl::TopZone),
        Action::Stop => Ok(TouchControl::BottomZone),
        Action::SteerLeft => Ok(TouchControl::LeftHalf),
        Action::SteerRight => Ok(TouchControl::RightHalf),
        Action::ExitLeft => Ok(TouchControl::FanLeft),
        Action::ExitRight => Ok(TouchControl::FanRight),
        Action::Autodrive | Action::Wild => {
            Err("no on-screen control: Settings → Controls (the menu button)")
        }
        Action::UTurn | Action::Rejoin => Err("no on-screen control: the menu's Ride page"),
        Action::Camera => Ok(TouchControl::TwoFingerDoubleTap),
        Action::Photo | Action::Video => Err("the menu's Captures page"),
        Action::Fullscreen => Err("the desktop's window key; a phone is fullscreen"),
        Action::Restart => Err("the menu's Ride page"),
        Action::GodMode => Err("the menu's Unicorn row; in flight its own touch controls"),
        Action::Strava => Err("the menu's Captures page"),
        Action::MuteMic | Action::MuteVoices => Err("the menu's Voice page"),
        Action::EchoTest => Err("the menu's Voice page (Devices and options → Echo test)"),
        Action::Map => Ok(TouchControl::Navi),
        Action::MapZoom => Err("Settings → Display"),
        Action::RiderPowerUp | Action::RiderPowerDown => {
            Err("the screen flies the unicorn; in the ride the top and bottom zones set the watts")
        }
    }
}

/// Every (action, device) cell an app's table must have.
pub fn cells(glue: Glue) -> Vec<(Action, Via)> {
    let mut out = Vec::new();
    for d in ACTIONS.iter().filter(|d| offered(d.action, glue)) {
        out.push((d.action, Via::Key));
        out.push((d.action, Via::Pad));
        if touch_control(d.action).is_ok() {
            out.push((d.action, Via::Touch));
        }
    }
    out
}

/// The pad rows of a table's source (its `rows!` list) that are
/// `#[ignore]`d: a bound pad button must work exactly like the key
/// (spec 3.2.5), so an ignored pad row hides an action system that reads
/// only the key (11.4.3 T2 found five; `ocw_ui::bindings::ActionInput`).
pub fn ignored_pad_rows(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut ignored = false;
    for line in source.lines().map(str::trim) {
        if line.starts_with("#[ignore") {
            ignored = true;
            continue;
        }
        if line.starts_with("#[") || line.starts_with("//") {
            continue;
        }
        if ignored
            && let Some((name, _)) = line.split_once(": ")
            && name.ends_with("_by_pad")
        {
            out.push(format!("{name} is ignored"));
        }
        ignored = false;
    }
    out
}

/// The cells `rows` lacks and the rows that are no cell (an action the
/// app does not offer, a touch row without a control), as lines; empty
/// when the table is complete.
pub fn missing(glue: Glue, rows: &[(Action, Via)]) -> Vec<String> {
    let want = cells(glue);
    let mut out: Vec<String> = want
        .iter()
        .filter(|c| !rows.contains(c))
        .map(|(a, v)| format!("no row for {} by {v:?} ({glue:?})", a.def().id))
        .collect();
    out.extend(rows.iter().filter(|r| !want.contains(r)).map(|(a, v)| {
        format!(
            "a row for {} by {v:?} that {glue:?} does not offer",
            a.def().id
        )
    }));
    for (i, r) in rows.iter().enumerate() {
        if rows[..i].contains(r) {
            out.push(format!("two rows for {} by {:?}", r.0.def().id, r.1));
        }
    }
    out
}

// ------------------------------------------------------------- the input

/// The keys of `a`'s first key binding (with Shift for `Shift+M`).
fn binding_keys(world: &World, a: Action) -> Vec<KeyCode> {
    let b = world
        .get_resource::<crate::bindings::ActiveBindings>()
        .cloned()
        .unwrap_or_default();
    let name = b.first_key(a).to_string();
    let mut keys = Vec::new();
    if name.starts_with("Shift+") {
        keys.push(KeyCode::ShiftLeft);
    }
    keys.extend(crate::bindings::key_code(&name));
    assert!(
        keys.last().is_some_and(|k| *k != KeyCode::ShiftLeft),
        "{} has no key",
        a.def().id
    );
    keys
}

/// Presses `a`'s key for one frame, then releases it (one more frame).
pub fn tap_key(app: &mut App, a: Action) {
    hold_key(app, a, 1);
}

/// Holds `a`'s key for `frames` frames, then releases it (one more frame).
pub fn hold_key(app: &mut App, a: Action, frames: usize) {
    let keys = binding_keys(app.world(), a);
    {
        let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        for k in &keys {
            input.press(*k);
        }
    }
    app.update();
    for _ in 1..frames {
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .clear();
        app.update();
    }
    let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    input.release_all();
    input.clear();
    app.update();
}

/// The test pad (spawned on first use).
#[derive(Resource, Clone, Copy)]
pub struct TestPad(pub Entity);

fn pad(app: &mut App) -> Entity {
    if let Some(p) = app.world().get_resource::<TestPad>() {
        return p.0;
    }
    let e = app.world_mut().spawn(Gamepad::default()).id();
    app.world_mut().insert_resource(TestPad(e));
    e
}

fn with_pad(app: &mut App, f: impl FnOnce(&mut Gamepad)) {
    let e = pad(app);
    f(&mut app.world_mut().get_mut::<Gamepad>(e).expect("the test pad"));
}

/// Presses `b` on the test pad for one frame, then releases it.
pub fn tap_button(app: &mut App, b: GamepadButton) {
    hold_button(app, b, 1);
}

/// Holds `b` on the test pad for `frames` frames, then releases it.
pub fn hold_button(app: &mut App, b: GamepadButton, frames: usize) {
    with_pad(app, |p| p.digital_mut().press(b));
    app.update();
    for _ in 1..frames {
        with_pad(app, |p| p.digital_mut().clear());
        app.update();
    }
    with_pad(app, |p| {
        p.digital_mut().release(b);
        p.digital_mut().clear();
    });
    app.update();
}

// ---------------------- the window's and the pads' own events (as winit
// and gilrs send them): for bugs between the event and `ButtonInput`

/// Adds Bevy's keyboard and gamepad systems, so rows can type with real
/// events ([`type_key`], [`raw_axis`]). The rows' other helpers set
/// `ButtonInput` directly, which these systems clear before `Update`: a
/// test uses one way or the other.
pub fn real_input(app: &mut App) {
    use bevy::input::{InputSystems, gamepad as g, keyboard as k};
    app.init_resource::<ButtonInput<k::Key>>()
        .add_message::<k::KeyboardInput>()
        .add_message::<k::KeyboardFocusLost>()
        .add_message::<g::RawGamepadEvent>()
        .add_message::<g::GamepadEvent>()
        .add_message::<g::GamepadConnectionEvent>()
        .add_message::<g::GamepadAxisChangedEvent>()
        .add_message::<g::GamepadButtonStateChangedEvent>()
        .add_message::<g::GamepadButtonChangedEvent>()
        .add_systems(
            PreUpdate,
            (
                k::keyboard_input_system,
                (
                    g::gamepad_connection_system,
                    g::gamepad_event_processing_system,
                )
                    .chain(),
            )
                .in_set(InputSystems),
        );
}

/// A key event of the window: `code` typing `logical`.
pub fn key_event(app: &mut App, code: KeyCode, logical: bevy::input::keyboard::Key, pressed: bool) {
    app.world_mut()
        .write_message(bevy::input::keyboard::KeyboardInput {
            key_code: code,
            logical_key: logical,
            state: if pressed {
                bevy::input::ButtonState::Pressed
            } else {
                bevy::input::ButtonState::Released
            },
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
}

/// Types `code` through the window's events, held for `frames` frames.
pub fn type_key(app: &mut App, code: KeyCode, frames: usize) {
    use bevy::input::keyboard::Key;
    let logical = match code {
        KeyCode::ArrowUp => Key::ArrowUp,
        KeyCode::ArrowDown => Key::ArrowDown,
        c => Key::Character(
            crate::bindings::key_name_of(c)
                .unwrap_or("?")
                .to_lowercase()
                .into(),
        ),
    };
    key_event(app, code, logical.clone(), true);
    for _ in 0..frames.max(1) {
        app.update();
    }
    key_event(app, code, logical, false);
    app.update();
}

/// Connects a gamepad as gilrs reports it; its entity.
pub fn connect_pad(app: &mut App, name: &str) -> Entity {
    use bevy::input::gamepad::{GamepadConnection, GamepadConnectionEvent, RawGamepadEvent};
    let e = app.world_mut().spawn_empty().id();
    let event = GamepadConnectionEvent::new(
        e,
        GamepadConnection::Connected {
            name: name.into(),
            vendor_id: None,
            product_id: None,
        },
    );
    app.world_mut().write_message(event.clone());
    app.world_mut()
        .write_message(RawGamepadEvent::Connection(event));
    app.update();
    e
}

/// An axis event of a connected gamepad.
pub fn raw_axis(app: &mut App, pad: Entity, axis: GamepadAxis, value: f32) {
    use bevy::input::gamepad::{RawGamepadAxisChangedEvent, RawGamepadEvent};
    app.world_mut()
        .write_message(RawGamepadEvent::Axis(RawGamepadAxisChangedEvent::new(
            pad, axis, value,
        )));
}

/// A button event of a connected gamepad (a trigger: how far it is pulled).
pub fn raw_button(app: &mut App, pad: Entity, button: GamepadButton, value: f32) {
    use bevy::input::gamepad::{RawGamepadButtonChangedEvent, RawGamepadEvent};
    app.world_mut()
        .write_message(RawGamepadEvent::Button(RawGamepadButtonChangedEvent::new(
            pad, button, value,
        )));
}

/// Holds the left stick at `x` for `frames` frames, then centres it.
pub fn hold_stick_x(app: &mut App, x: f32, frames: usize) {
    with_pad(app, |p| {
        p.analog_mut().set(GamepadAxis::LeftStickX, x);
    });
    for _ in 0..frames {
        app.update();
    }
    with_pad(app, |p| {
        p.analog_mut().set(GamepadAxis::LeftStickX, 0.0);
    });
    app.update();
}

/// Puts Stop (↓) down by `via` and runs one frame: the key pressed, the
/// left trigger pulled (from rest: a frame learns its resting value
/// first), a finger on the screen's bottom zone. It stays down through
/// [`held_frame`] until [`stop_up`] (the soft lock's rows, spec 3.2 *Soft
/// lock at 0 W*: held versus pressed again).
pub fn stop_down(app: &mut App, via: Via) {
    match via {
        Via::Key => {
            let keys = binding_keys(app.world(), Action::Stop);
            let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            for k in &keys {
                input.press(*k);
            }
        }
        Via::Pad => {
            with_pad(app, |p| {
                p.analog_mut().set(GamepadButton::LeftTrigger2, 0.0);
            });
            app.update();
            with_pad(app, |p| {
                p.analog_mut().set(GamepadButton::LeftTrigger2, 1.0);
            });
        }
        Via::Touch => {
            touch(
                app,
                43,
                TouchPhase::Started,
                touch_at(TouchControl::BottomZone),
            );
        }
    }
    app.update();
}

/// One more frame with what is down kept down (the keys' and buttons'
/// "just pressed" cleared, as a real frame does).
pub fn held_frame(app: &mut App) {
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .clear();
    if app.world().get_resource::<TestPad>().is_some() {
        with_pad(app, |p| p.digital_mut().clear());
    }
    app.update();
}

/// Lets Stop go by `via` (after [`stop_down`]) and runs one frame.
pub fn stop_up(app: &mut App, via: Via) {
    match via {
        Via::Key => {
            let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            input.release_all();
            input.clear();
        }
        Via::Pad => {
            with_pad(app, |p| {
                p.analog_mut().set(GamepadButton::LeftTrigger2, 0.0);
            });
        }
        Via::Touch => {
            touch(
                app,
                43,
                TouchPhase::Ended,
                touch_at(TouchControl::BottomZone),
            );
        }
    }
    app.update();
}

/// Pulls the left trigger for a few frames (from rest: the first frame
/// learns its resting value), then lets it go.
pub fn pull_left_trigger(app: &mut App) {
    with_pad(app, |p| {
        p.analog_mut().set(GamepadButton::LeftTrigger2, 0.0);
    });
    app.update();
    with_pad(app, |p| {
        p.analog_mut().set(GamepadButton::LeftTrigger2, 1.0);
    });
    for _ in 0..3 {
        app.update();
    }
    with_pad(app, |p| {
        p.analog_mut().set(GamepadButton::LeftTrigger2, 0.0);
    });
    app.update();
}

/// Bevy's touches from `TouchInput` messages (what `InputPlugin` does for
/// touches, without its keyboard and pad systems).
pub fn add_touches(app: &mut App) {
    app.add_message::<TouchInput>()
        .init_resource::<Touches>()
        .add_systems(PreUpdate, touch_screen_input_system);
}

fn touch(app: &mut App, id: u64, phase: TouchPhase, at: Vec2) {
    app.world_mut().write_message(TouchInput {
        phase,
        position: at,
        window: Entity::PLACEHOLDER,
        force: None,
        id,
    });
}

/// A finger at `at` (window pixels, 1280 × 720) for `frames` frames, then
/// lifted.
pub fn hold_touch(app: &mut App, at: Vec2, frames: usize) {
    touch(app, 41, TouchPhase::Started, at);
    for _ in 0..frames.max(1) {
        app.update();
    }
    touch(app, 41, TouchPhase::Ended, at);
    app.update();
}

/// Where a touch control is on a 1280 × 720 window (the junction fan's
/// arrows from its geometry, as `ocw_render::junction` draws them).
pub fn touch_at(c: TouchControl) -> Vec2 {
    let fan = ocw_render::junction::fan_geometry(Vec2::new(1280.0, 720.0), 1.0);
    match c {
        TouchControl::TopZone => Vec2::new(640.0, 100.0),
        TouchControl::BottomZone => Vec2::new(640.0, 650.0),
        TouchControl::LeftHalf => Vec2::new(150.0, 400.0),
        TouchControl::RightHalf => Vec2::new(1100.0, 400.0),
        TouchControl::FanLeft => Vec2::new(fan.pivot.x - 60.0, fan.pivot.y - 2.0),
        TouchControl::FanRight => Vec2::new(fan.pivot.x + 60.0, fan.pivot.y - 2.0),
        TouchControl::TwoFingerDoubleTap => Vec2::new(600.0, 400.0),
        TouchControl::Navi => Vec2::new(1140.0, 550.0),
    }
}

/// Two fingers tapped twice, 60 ms apart (the camera's reset).
pub fn two_finger_double_tap(app: &mut App, at: Vec2) {
    let b = at + Vec2::new(80.0, 0.0);
    for ids in [(51, 52), (53, 54)] {
        touch(app, ids.0, TouchPhase::Started, at);
        touch(app, ids.1, TouchPhase::Started, b);
        app.update();
        touch(app, ids.0, TouchPhase::Ended, at);
        touch(app, ids.1, TouchPhase::Ended, b);
        app.update();
    }
}

// ------------------------------------------- the camera (spec 3.2.6)

/// The camera's moves that are no bindable action: orbit and zoom (the
/// reset is [`Action::Camera`]). Each has a row by key, pad and touch in
/// both apps' tables ([`camera_cells`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CameraMove {
    /// Shift + →, the right stick, a two-finger drag.
    Orbit,
    /// +, LB + the right stick up, a pinch.
    Zoom,
}

/// Every camera cell an app's table must have.
pub fn camera_cells() -> Vec<(CameraMove, Via)> {
    let mut out = Vec::new();
    for m in [CameraMove::Orbit, CameraMove::Zoom] {
        for v in [Via::Key, Via::Pad, Via::Touch] {
            out.push((m, v));
        }
    }
    out
}

/// The camera cells `rows` lacks, as lines.
pub fn camera_missing(rows: &[(CameraMove, Via)]) -> Vec<String> {
    camera_cells()
        .into_iter()
        .filter(|c| !rows.contains(c))
        .map(|(m, v)| format!("no camera row for {m:?} by {v:?}"))
        .collect()
}

/// Does `m` through `via` for `frames` frames: Shift + → / + held, the
/// right stick right / LB + up held, two fingers dragged right / spread.
pub fn press_camera(app: &mut App, m: CameraMove, via: Via, frames: usize) {
    let frames = frames.max(2);
    match via {
        Via::Key => {
            let keys: &[KeyCode] = match m {
                CameraMove::Orbit => &[KeyCode::ShiftLeft, KeyCode::ArrowRight],
                CameraMove::Zoom => &[KeyCode::Equal],
            };
            {
                let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                for k in keys {
                    input.press(*k);
                }
            }
            for _ in 0..frames {
                app.update();
                app.world_mut()
                    .resource_mut::<ButtonInput<KeyCode>>()
                    .clear();
            }
            let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            input.release_all();
            input.clear();
            app.update();
        }
        Via::Pad => {
            let set = |app: &mut App, on: bool| {
                let v = if on { 1.0 } else { 0.0 };
                with_pad(app, |p| match m {
                    CameraMove::Orbit => {
                        p.analog_mut().set(GamepadAxis::RightStickX, v);
                    }
                    CameraMove::Zoom => {
                        p.analog_mut().set(GamepadAxis::RightStickY, v);
                        if on {
                            p.digital_mut().press(GamepadButton::LeftTrigger);
                        } else {
                            p.digital_mut().release(GamepadButton::LeftTrigger);
                        }
                    }
                });
            };
            set(app, true);
            for _ in 0..frames {
                app.update();
                with_pad(app, |p| p.digital_mut().clear());
            }
            set(app, false);
            with_pad(app, |p| p.digital_mut().clear());
            app.update();
        }
        Via::Touch => {
            let (a0, b0) = (Vec2::new(500.0, 400.0), Vec2::new(700.0, 400.0));
            touch(app, 61, TouchPhase::Started, a0);
            touch(app, 62, TouchPhase::Started, b0);
            app.update();
            let (mut a, mut b) = (a0, b0);
            for _ in 0..frames {
                match m {
                    CameraMove::Orbit => {
                        a.x += 8.0;
                        b.x += 8.0;
                    }
                    CameraMove::Zoom => {
                        a.x -= 8.0;
                        b.x += 8.0;
                    }
                }
                touch(app, 61, TouchPhase::Moved, a);
                touch(app, 62, TouchPhase::Moved, b);
                app.update();
            }
            touch(app, 61, TouchPhase::Ended, a);
            touch(app, 62, TouchPhase::Ended, b);
            app.update();
        }
    }
}

// ------------------------------------- pinch per view (the user, 2026-12-01)

/// The views a two-finger pinch zooms (the user, 2026-12-01: "touch
/// gestures: implement pinch and zoom"); each app's table has a touch row
/// per view ([`pinch_missing`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PinchView {
    /// The ride: the chase camera's distance (also [`CameraMove::Zoom`]).
    RideCamera,
    /// The HUD's navigation map: a pinch over it steps the map's zoom,
    /// not the camera's.
    NaviMap,
    /// The workshop's stand (the orbit's distance), room and dressing
    /// room (`ocw_ui::workshop`).
    Workshop,
}

pub const PINCH_VIEWS: [PinchView; 3] = [
    PinchView::RideCamera,
    PinchView::NaviMap,
    PinchView::Workshop,
];

/// The pinch views `rows` lacks, as lines.
pub fn pinch_missing(rows: &[PinchView]) -> Vec<String> {
    PINCH_VIEWS
        .into_iter()
        .filter(|v| !rows.contains(v))
        .map(|v| format!("no pinch row for {v:?}"))
        .collect()
}

/// Two fingers around `mid` (window px), spread apart (`out`) or pinched
/// together by 8 px each per frame for `frames` frames, then lifted.
pub fn pinch(app: &mut App, mid: Vec2, out: bool, frames: usize) {
    let half = if out { 40.0 } else { 120.0 };
    let (mut a, mut b) = (mid - Vec2::X * half, mid + Vec2::X * half);
    touch(app, 71, TouchPhase::Started, a);
    touch(app, 72, TouchPhase::Started, b);
    app.update();
    let step = if out { 8.0 } else { -8.0 };
    for _ in 0..frames.max(2) {
        a.x -= step;
        b.x += step;
        touch(app, 71, TouchPhase::Moved, a);
        touch(app, 72, TouchPhase::Moved, b);
        app.update();
    }
    touch(app, 71, TouchPhase::Ended, a);
    touch(app, 72, TouchPhase::Ended, b);
    app.update();
}

/// The workshop's pinch row through the app's glue: open the workshop
/// (unlocked: the browser locks it signed out), go to the stand, spread
/// two fingers – the orbit comes closer; back in the room a pinch zooms
/// the room. `window` is the rig's window size (the touches' space).
pub fn workshop_pinch_row(app: &mut App, window: Vec2) {
    use crate::workshop::WorkshopState;
    if let Some(mut h) = app
        .world_mut()
        .get_resource_mut::<crate::workshop::WorkshopHost>()
    {
        h.requires_account = false;
    }
    let run = |app: &mut App, line: &str, frames: usize| {
        app.world_mut()
            .resource_mut::<ocw_render::console::ConsoleState>()
            .queue(line);
        for _ in 0..frames {
            app.update();
        }
    };
    let scene = |app: &App| {
        app.world()
            .resource::<WorkshopState>()
            .scene
            .clone()
            .expect("the workshop is open")
    };
    run(app, "workshop open", 30);
    run(app, "workshop room", 60);
    // The room: a pinch zooms it.
    let before = scene(app).room_zoom;
    pinch(app, window / 2.0, true, 10);
    let after = scene(app).room_zoom;
    assert!(
        after < before - 0.05,
        "the room zoomed in: {before} → {after}"
    );
    // The bike beside the panel likewise.
    run(app, "workshop back", 60);
    let view = scene(app).view();
    assert!(view.shot().is_some(), "at the panel: {view:?}");
    let before = scene(app).room_zoom;
    pinch(app, window / 2.0, false, 10);
    let after = scene(app).room_zoom;
    assert!(
        after > before + 0.05,
        "pinched together: farther, {before} → {after}"
    );
    run(app, "workshop close", 30);
}

/// Presses `a` once through `via`: a key tap, a pad button (bound first
/// when it has none), the stick or trigger held, a touch on its control.
/// `hold` frames for the held inputs (steering).
pub fn press(app: &mut App, a: Action, via: Via, hold: usize) {
    match via {
        Via::Key => hold_key(app, a, hold.max(1)),
        Via::Pad => match pad_press(a) {
            PadPress::Button(b) => hold_button(app, b, hold.max(1)),
            PadPress::Bound(b) => {
                bind_pad(app, a, b);
                hold_button(app, b, hold.max(1));
            }
            PadPress::StickX(x) => hold_stick_x(app, x, hold.max(1)),
            PadPress::LeftTrigger => pull_left_trigger(app),
            PadPress::Hold(b, frames) => hold_button(app, b, frames),
        },
        Via::Touch => {
            let c = touch_control(a).unwrap_or_else(|why| panic!("{}: {why}", a.def().id));
            if c == TouchControl::Navi {
                // The tests' apps have no HUD drawing: where the navi is
                // at 1280 × 720.
                app.world_mut()
                    .get_resource_or_init::<ocw_render::navi_map::NaviMapInfo>()
                    .rect = Some([1014.0, 369.0, 254.0, 327.0]);
                app.update();
            }
            if c == TouchControl::TwoFingerDoubleTap {
                two_finger_double_tap(app, touch_at(c));
                return;
            }
            let frames = match c {
                TouchControl::LeftHalf | TouchControl::RightHalf => hold.max(1),
                _ => 1,
            };
            hold_touch(app, touch_at(c), frames);
        }
    }
}

/// Binds `a` to pad button `b` through the console's `bind --pad` (the
/// Input mapping page's path: the setting, then the active bindings).
pub fn bind_pad(app: &mut App, a: Action, b: GamepadButton) {
    let name = crate::bindings::pad_name_of(b).expect("a bindable button");
    if app
        .world()
        .get_resource::<crate::bindings::ActiveBindings>()
        .is_some_and(|ab| ab.pad(a) == name)
    {
        return;
    }
    app.world_mut()
        .resource_mut::<ocw_render::console::ConsoleState>()
        .queue(format!("bind --pad {} {name}", a.def().id));
    app.update();
    app.update();
    let now = app
        .world()
        .resource::<crate::bindings::ActiveBindings>()
        .pad(a)
        .to_string();
    assert_eq!(now, name, "bind --pad {}", a.def().id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_has_its_cells_and_the_browser_leaves_out_the_desktops() {
        let desktop = cells(Glue::Desktop);
        let browser = cells(Glue::Browser);
        for d in &ACTIONS {
            assert!(desktop.contains(&(d.action, Via::Key)), "{}", d.id);
            assert!(desktop.contains(&(d.action, Via::Pad)), "{}", d.id);
            assert_eq!(
                browser.contains(&(d.action, Via::Key)),
                !d.desktop_only,
                "{}",
                d.id
            );
        }
        // Eight touch controls: power, steering, the fan's arrows, the
        // camera's reset (spec 3.2.6 Q4), the navi's tap (3.2 H2).
        assert_eq!(desktop.iter().filter(|c| c.1 == Via::Touch).count(), 8);
        assert_eq!(missing(Glue::Desktop, &desktop), Vec::<String>::new());
        let mut short = desktop.clone();
        short.retain(|c| *c != (Action::ExitLeft, Via::Key));
        short.push((Action::Photo, Via::Touch));
        assert_eq!(
            missing(Glue::Desktop, &short),
            vec![
                "no row for exit_left by Key (Desktop)".to_string(),
                "a row for photo by Touch that Desktop does not offer".to_string()
            ]
        );
    }

    #[test]
    fn a_pad_row_presses_the_default_button_or_binds_a_free_one() {
        assert_eq!(
            pad_press(Action::ExitLeft),
            PadPress::Button(GamepadButton::DPadLeft)
        );
        assert_eq!(
            pad_press(Action::Restart),
            PadPress::Bound(GamepadButton::LeftTrigger)
        );
        // Spec 3.2.6 Q3: R3 resets the camera, Select held 1 s mutes the
        // voices.
        assert_eq!(
            pad_press(Action::Camera),
            PadPress::Button(GamepadButton::RightThumb)
        );
        assert_eq!(
            pad_press(Action::MuteVoices),
            PadPress::Hold(GamepadButton::Select, 55)
        );
        assert_eq!(camera_cells().len(), 6);
        assert_eq!(camera_missing(&camera_cells()), Vec::<String>::new());
        // The free button is no action's default.
        assert!(ACTIONS.iter().all(|d| d.pad != "LB"));
    }
}
