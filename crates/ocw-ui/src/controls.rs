//! Bevy's keyboard and gamepads → the menu's buttons
//! (`ocw_client::menu::controls::Pressed`, spec §3.2.1). The mapping table
//! is in `ocw_client::menu::controls`. In the browser the gamepads come
//! through the same `Gamepad` entities: Bevy's gilrs backend reads the
//! browser's Gamepad API on wasm32 (spec §14 Phase 10, B6).

use bevy::prelude::*;
pub use ocw_client::menu::controls::*;

/// The keyboard's menu keys.
pub fn keyboard(keys: &ButtonInput<KeyCode>) -> Pressed {
    let any = |k: &[KeyCode]| keys.any_just_pressed(k.iter().copied());
    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    let tab = keys.just_pressed(KeyCode::Tab);
    Pressed {
        escape: keys.just_pressed(KeyCode::Escape),
        start: false,
        back: keys.just_pressed(KeyCode::Backspace),
        confirm: any(&[KeyCode::Enter, KeyCode::NumpadEnter, KeyCode::Space]),
        left: keys.just_pressed(KeyCode::ArrowLeft),
        right: keys.just_pressed(KeyCode::ArrowRight),
        fine: shift,
        tab: dir(
            any(&[KeyCode::KeyQ, KeyCode::PageUp]),
            any(&[KeyCode::KeyE, KeyCode::PageDown]),
        ),
        step: match (tab, shift) {
            (false, _) => 0,
            (true, false) => 1,
            (true, true) => -1,
        },
        held: dir(
            keys.pressed(KeyCode::ArrowUp),
            keys.pressed(KeyCode::ArrowDown),
        ),
        tapped: dir(
            keys.just_pressed(KeyCode::ArrowUp),
            keys.just_pressed(KeyCode::ArrowDown),
        ),
    }
}

/// One gamepad's menu buttons this frame; `swap`: Confirm is East and
/// Back South (setting `controls.pad_confirm east`, spec §3.2.1 M9).
pub fn pad_state(p: &Gamepad, swap: bool) -> PadState {
    let (confirm, back) = if swap {
        (GamepadButton::East, GamepadButton::South)
    } else {
        (GamepadButton::South, GamepadButton::East)
    };
    PadState {
        start: p.just_pressed(GamepadButton::Start),
        south: p.just_pressed(confirm),
        east: p.just_pressed(back),
        dpad_up: p.pressed(GamepadButton::DPadUp),
        dpad_down: p.pressed(GamepadButton::DPadDown),
        dpad_up_pressed: p.just_pressed(GamepadButton::DPadUp),
        dpad_down_pressed: p.just_pressed(GamepadButton::DPadDown),
        dpad_left: p.just_pressed(GamepadButton::DPadLeft),
        dpad_right: p.just_pressed(GamepadButton::DPadRight),
        lb: p.just_pressed(GamepadButton::LeftTrigger),
        rb: p.just_pressed(GamepadButton::RightTrigger),
        stick_y: p.get(GamepadAxis::LeftStickY).unwrap_or(0.0),
    }
}

/// The keyboard and every gamepad, merged (`swap`: the pads' Confirm and
/// Back swapped).
pub fn pressed<'a>(
    keys: Option<&ButtonInput<KeyCode>>,
    pads: impl IntoIterator<Item = &'a Gamepad>,
    swap: bool,
) -> Pressed {
    pads.into_iter()
        .fold(keys.map(keyboard).unwrap_or_default(), |p, pad| {
            p.merge(gamepad(pad_state(pad, swap)))
        })
}

/// The ride's gamepad input of one frame from all pads (spec §3.2.2; the
/// desktop and the browser alike): "faster" and "stop" from the D-pad,
/// the left stick and the triggers (`ocw_client::input::pad_throttle`),
/// the steering stick, the buttons pressed this frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PadRide {
    /// "Faster" is held / went down this frame; "stop" is held / went
    /// down.
    pub up: bool,
    pub up_pressed: bool,
    pub down: bool,
    pub down_pressed: bool,
    /// The left stick's X with the largest deflection (−1 … 1).
    pub stick_x: f32,
}

/// What [`RidePads`] remembers between frames: the triggers' resting
/// values per pad and last frame's throttle.
#[derive(Debug, Default)]
pub struct RidePads {
    was: (bool, bool),
    rest: std::collections::HashMap<Entity, [Option<f32>; 2]>,
    /// The pads whose left stick was seen centred: before that its Y does
    /// not count. An axis that rests deflected (a device that reads −1 at
    /// rest, a drifting stick) held "stop" for good, which took every ↑
    /// back at once (v9.77).
    centred: std::collections::HashSet<Entity>,
}

impl RidePads {
    /// This frame's [`PadRide`] from `pads` with the default buttons.
    pub fn read<'a>(&mut self, pads: impl IntoIterator<Item = (Entity, &'a Gamepad)>) -> PadRide {
        self.read_bound(pads, &crate::bindings::ActiveBindings::default())
    }

    /// This frame's [`PadRide`]: "faster" and "stop" on the buttons of the
    /// bindings (spec §3.2.1 M9; the stick and the triggers are fixed).
    pub fn read_bound<'a>(
        &mut self,
        pads: impl IntoIterator<Item = (Entity, &'a Gamepad)>,
        bindings: &crate::bindings::ActiveBindings,
    ) -> PadRide {
        use ocw_client::bindings::Action;
        use ocw_client::input::{pad_throttle, trigger_pull};
        let mut seen = Vec::new();
        let mut stick_x = 0.0f32;
        let (mut up, mut down) = (false, false);
        for (e, p) in pads {
            seen.push(e);
            let rest = self.rest.entry(e).or_default();
            let rt = trigger_pull(
                p.get(GamepadButton::RightTrigger2).unwrap_or(0.0),
                &mut rest[0],
            );
            let lt = trigger_pull(
                p.get(GamepadButton::LeftTrigger2).unwrap_or(0.0),
                &mut rest[1],
            );
            let y = p.get(GamepadAxis::LeftStickY).unwrap_or(0.0);
            if y.abs() < ocw_client::input::STICK_DEAD_ZONE {
                self.centred.insert(e);
            }
            let y = if self.centred.contains(&e) { y } else { 0.0 };
            let (pu, pd) = pad_throttle(
                y,
                bindings.pad_pressed(Action::Faster, [p]),
                bindings.pad_pressed(Action::Stop, [p]),
                rt,
                lt,
            );
            up |= pu;
            down |= pd;
            let x = p.get(GamepadAxis::LeftStickX).unwrap_or(0.0);
            if x.abs() > stick_x.abs() {
                stick_x = x;
            }
        }
        self.rest.retain(|e, _| seen.contains(e));
        self.centred.retain(|e| seen.contains(e));
        let out = PadRide {
            up,
            up_pressed: up && !self.was.0,
            down,
            down_pressed: down && !self.was.1,
            stick_x,
        };
        self.was = (up, down);
        out
    }
}

/// The keyboard power's keys of this frame (bound: Faster, Stop) with the
/// pads' throttle. No key changes the power by 10 W (spec 3.2.5: Page Up
/// / Page Down no longer do; the touch buttons' ±10 W are added by the
/// apps).
pub fn throttle_keys(
    b: &crate::bindings::ActiveBindings,
    keys: &ButtonInput<KeyCode>,
    pad: &PadRide,
) -> ocw_client::input::ThrottleKeys {
    use ocw_client::bindings::Action;
    ocw_client::input::ThrottleKeys {
        up_pressed: b.key_just_pressed(Action::Faster, keys) || pad.up_pressed,
        up_held: b.key_pressed(Action::Faster, keys) || pad.up,
        down_pressed: b.key_just_pressed(Action::Stop, keys) || pad.down_pressed,
        down_held: b.key_pressed(Action::Stop, keys) || pad.down,
        plus_10: false,
        minus_10: false,
        slower_pressed: false,
        slower_held: false,
        slower_hold_start: false,
    }
}

/// The free ride's keys of one frame, the same in both apps (spec 2.2.1,
/// 3.2.5): U-turn (U, East unless an event's results panel takes it),
/// back to the route (J, North unless Select is held: the unicorn's
/// chord) and the junction exits (Delete / Q and Page Down / E, the
/// D-pad left / right). ← / → never choose an exit: they steer. Returns
/// the messages for the server and the log lines; the exit choice goes
/// out with the client's `turn_message`.
pub fn free_ride_keys<'a>(
    b: &crate::bindings::ActiveBindings,
    keys: &ButtonInput<KeyCode>,
    pads: impl IntoIterator<Item = &'a Gamepad>,
    client: &mut ocw_client::client::ClientCore,
    now: f64,
) -> (Vec<Vec<u8>>, Vec<String>) {
    use ocw_client::bindings::Action;
    use ocw_client::input::{JunctionKey, junction_key};
    let (mut msgs, mut said) = (Vec::new(), Vec::new());
    if !client.is_free_ride() {
        return (msgs, said);
    }
    let pads: Vec<&Gamepad> = pads.into_iter().collect();
    let key = |a| b.key_just_pressed(a, keys);
    let pad = |a| b.pad_just_pressed(a, pads.iter().copied());
    let results = client.results_input(now);
    let select = pads.iter().any(|p| p.pressed(GamepadButton::Select));
    if (key(Action::UTurn) || (pad(Action::UTurn) && !results))
        && let Some(msg) = client.u_turn(now)
    {
        said.push("U-turn".into());
        msgs.push(msg);
    }
    if key(Action::Rejoin) || (pad(Action::Rejoin) && !select) {
        match client.rejoin_route() {
            Ok(msg) => {
                said.push(
                    if client.rejoining_road() {
                        "returning to the road"
                    } else {
                        "rejoining the route"
                    }
                    .into(),
                );
                msgs.push(msg);
            }
            Err(e) => said.push(format!("no rejoin: {e}")),
        }
    }
    if let JunctionKey::Select(steps) = junction_key(
        key(Action::ExitLeft) || pad(Action::ExitLeft),
        key(Action::ExitRight) || pad(Action::ExitRight),
    ) && let Some(s) = client.turn(steps)
    {
        said.push(s);
    }
    (msgs, said)
}

/// Whether any pad pressed `b` this frame.
pub fn any_just_pressed<'a>(pads: impl IntoIterator<Item = &'a Gamepad>, b: GamepadButton) -> bool {
    pads.into_iter().any(|p| p.just_pressed(b))
}

// ------------------------------------------------- the camera (spec 3.2.6)

/// One frame of the ride camera's input from the pads and the keys (spec
/// 3.2.6 C2): the right stick with the largest deflection looks, the LB
/// of that same pad makes it zoom, any pad's camera button (R3) resets;
/// Shift + arrows look as a full deflection, + / − zoom (keys not bound
/// to an action).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CameraFrame {
    /// The shaped look (right, up), −1 … 1.
    pub look: (f32, f32),
    /// The zoom, −1 … 1 (positive: closer).
    pub zoom: f32,
    /// LB held on the looking pad.
    pub zoom_held: bool,
    pub reset: bool,
    /// A pad was used this frame (a button, a stick or a trigger).
    pub pad_used: bool,
}

/// The pads' part of [`CameraFrame`].
pub fn camera_pads<'a>(
    pads: impl IntoIterator<Item = &'a Gamepad>,
    bindings: &crate::bindings::ActiveBindings,
) -> CameraFrame {
    use ocw_client::camera_stick::shape;
    let pads: Vec<&Gamepad> = pads.into_iter().collect();
    let mut out = CameraFrame::default();
    let mut best = 0.0f32;
    for p in pads.iter() {
        let raw = (
            p.get(GamepadAxis::RightStickX).unwrap_or(0.0),
            p.get(GamepadAxis::RightStickY).unwrap_or(0.0),
        );
        let s = shape(raw.0, raw.1);
        let m = s.0.hypot(s.1);
        if m > best {
            best = m;
            let lb = p.pressed(GamepadButton::LeftTrigger);
            out.zoom_held = lb;
            if lb {
                out.look = (0.0, 0.0);
                out.zoom = s.1;
            } else {
                out.look = s;
                out.zoom = 0.0;
            }
        }
        let left = (
            p.get(GamepadAxis::LeftStickX).unwrap_or(0.0),
            p.get(GamepadAxis::LeftStickY).unwrap_or(0.0),
        );
        out.pad_used |=
            m > 0.0 || left.0.hypot(left.1) > 0.3 || p.get_just_pressed().next().is_some();
    }
    out.reset =
        bindings.pad_just_pressed(ocw_client::bindings::Action::Camera, pads.iter().copied());
    out
}

/// The keys' part of [`CameraFrame`]: Shift + arrows look, + / − zoom.
pub fn camera_keys(
    keys: &ButtonInput<KeyCode>,
    bindings: &crate::bindings::ActiveBindings,
) -> CameraFrame {
    use ocw_client::bindings::{ZOOM_IN_KEYS, ZOOM_OUT_KEYS};
    let mut out = CameraFrame::default();
    if keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]) {
        let axis = |plus: KeyCode, minus: KeyCode| {
            f32::from(i8::from(keys.pressed(plus)) - i8::from(keys.pressed(minus)))
        };
        out.look = (
            axis(KeyCode::ArrowRight, KeyCode::ArrowLeft),
            axis(KeyCode::ArrowUp, KeyCode::ArrowDown),
        );
    }
    let held = |names: &[&str]| {
        names.iter().any(|n| {
            !bindings.key_bound(n) && crate::bindings::key_code(n).is_some_and(|k| keys.pressed(k))
        })
    };
    out.zoom = f32::from(i8::from(held(ZOOM_IN_KEYS)) - i8::from(held(ZOOM_OUT_KEYS)));
    out
}

/// A stick fed by the console (`camera.stick X Y [SECONDS] [--zoom]`,
/// spec 3.2.6 C6; scenes cannot plug in a pad): taken as one more pad's
/// right stick (raw values, shaped like a real one; `--zoom`: LB held).
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct StickFeed {
    pub x: f32,
    pub y: f32,
    pub zoom: bool,
    /// Until this game time (s); `None`: until the next `camera.stick`.
    pub until: Option<f64>,
    /// A reset (R3) on the next frame (`camera.stick --reset`).
    pub reset: bool,
}

impl StickFeed {
    fn active(&self, now: f64) -> bool {
        (self.x, self.y) != (0.0, 0.0) && self.until.is_none_or(|t| now < t)
    }
}

/// `camera.stick X Y [SECONDS] [--zoom] [--reset]` (Permission `Dev`).
pub fn register_camera_commands(app: &mut App) {
    use clap::{Arg, ArgAction, Command, value_parser};
    use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
    app.init_resource::<StickFeed>()
        .console_command(ConsoleCommand::new(
            Permission::Dev,
            Command::new("camera.stick")
                .about("Hold the right stick at X Y (-1 … 1, up positive) for SECONDS (default: until the next camera.stick), as a gamepad does (spec 3.2.6 C6); --zoom: LB held; --reset: R3")
                .arg(Arg::new("x").allow_negative_numbers(true).value_parser(value_parser!(f32)))
                .arg(Arg::new("y").allow_negative_numbers(true).value_parser(value_parser!(f32)))
                .arg(Arg::new("seconds").value_parser(value_parser!(f64)))
                .arg(Arg::new("zoom").long("zoom").action(ArgAction::SetTrue))
                .arg(Arg::new("reset").long("reset").action(ArgAction::SetTrue)),
            |world, m| {
                let now = world.get_resource::<Time>().map_or(0.0, |t| t.elapsed_secs_f64());
                let x = m.get_one::<f32>("x").copied().unwrap_or(0.0).clamp(-1.0, 1.0);
                let y = m.get_one::<f32>("y").copied().unwrap_or(0.0).clamp(-1.0, 1.0);
                let secs = m.get_one::<f64>("seconds").copied();
                let feed = StickFeed {
                    x,
                    y,
                    zoom: m.get_flag("zoom"),
                    until: secs.map(|s| now + s.max(0.0)),
                    reset: m.get_flag("reset"),
                };
                world.insert_resource(feed);
                Ok(match (feed.reset, secs) {
                    (true, _) => "camera: reset (R3)".to_string(),
                    (_, Some(s)) => format!("right stick at {x:.2} {y:.2} for {s:.1} s"),
                    (_, None) => format!("right stick at {x:.2} {y:.2}"),
                })
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("camera.where")
                .about("Print the chase camera's orbit: yaw (0 = behind), pitch in degrees, distance in m (spec 3.2.6; the browser test)"),
            |world, _| {
                let o = world
                    .get_resource::<ocw_render::camera::CameraOrbit>()
                    .copied()
                    .unwrap_or_default();
                Ok(format!(
                    "camera orbit yaw {:.0}, pitch {:.0}, distance {:.1} m",
                    o.yaw.to_degrees(),
                    o.pitch.to_degrees(),
                    o.distance
                ))
            },
        ));
}

/// Whether a pad or the keyboard / mouse was used last (the HUD's key
/// line shows the pad's camera hint while a pad is, and for 5 s the first
/// time one is used in a ride; spec 3.2.6 C4).
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct PadHint {
    pub pad: bool,
    /// The first pad use's hint shows until then (game time, s).
    pub first_until: Option<f64>,
}

/// How long the pad's camera hint shows after the first pad use (s).
pub const PAD_HINT_S: f64 = 5.0;

/// The settings of the camera ([`ocw_render::camera::CameraFeel`]) from
/// the registry: `controls.camera_stick`, `controls.camera_reset_after`,
/// `controls.camera_sensitivity`, `controls.invert_y`,
/// `display.reduced_motion`.
pub fn camera_feel_of(s: &ocw_client::settings::Settings) -> ocw_render::camera::CameraFeel {
    use ocw_client::camera_stick::{Feel, ResetAfter, Settings};
    let get = |k: &str| s.get(k).map(|v| v.to_string()).unwrap_or_default();
    ocw_render::camera::CameraFeel {
        settings: Settings {
            feel: Feel {
                sensitivity: get("controls.camera_sensitivity")
                    .parse::<f32>()
                    .map_or(1.0, |p| p / 100.0),
                invert_y: get("controls.invert_y") == "on",
            },
            reset_after: get("controls.camera_reset_after")
                .parse()
                .unwrap_or(ResetAfter::Never),
            reduced_motion: get("display.reduced_motion") == "on",
        },
        stick: get("controls.camera_stick") != "off",
    }
}

/// Keeps [`ocw_render::camera::CameraFeel`] up to date with the settings.
pub fn camera_feel(
    settings: Option<Res<crate::settings::UserSettings>>,
    mut feel: ResMut<ocw_render::camera::CameraFeel>,
) {
    let Some(s) = settings else { return };
    if !s.is_changed() && !feel.is_added() {
        return;
    }
    let next = camera_feel_of(&s.settings);
    if *feel != next {
        *feel = next;
    }
}

/// What [`camera_input`] writes besides the camera's input: the pad
/// hint, the HUD's key line, the headset's recentre, the console's stick;
/// and the camera's settings it reads (the stick's switch).
type CameraOut<'w> = (
    ResMut<'w, PadHint>,
    Option<ResMut<'w, ocw_render::hud::RideKeys>>,
    Option<ResMut<'w, ocw_render::vr::VrSession>>,
    Option<ResMut<'w, StickFeed>>,
    Option<Res<'w, ocw_render::camera::CameraFeel>>,
);

/// The ride camera's input of this frame from the pads and the keys
/// ([`camera_pads`], [`camera_keys`]) into
/// [`ocw_render::camera::CameraInput`]; only in the ride's input context
/// and not in unicorn flight (the stick looks there, + / − climb). In VR
/// (a headset shows the ride) the stick does nothing and the camera
/// button recentres the view (spec 3.2.6 Q5). `controls.camera_stick off`
/// silences the pads' look and zoom here – only theirs: Shift + arrows
/// and the keys + / − still orbit and zoom, and restart *Reset camera view
/// after*'s timer like every camera input (before 2026-12-16 the switch was applied
/// to the whole input in `orbit_step` and turned the keys off too).
#[allow(clippy::too_many_arguments)] // a Bevy system
pub fn camera_input(
    keys: Option<Res<ButtonInput<KeyCode>>>,
    pads: Query<&Gamepad>,
    bindings: Option<Res<crate::bindings::ActiveBindings>>,
    context: Option<Res<ocw_render::menu::InputContext>>,
    view: Option<Res<ocw_render::RideView>>,
    time: Option<Res<Time>>,
    mut input: ResMut<ocw_render::camera::CameraInput>,
    (mut hint, mut ride_keys, vr, feed, feel): CameraOut,
) {
    if !ocw_render::menu::ride_input(context) || view.as_ref().is_some_and(|v| v.flight.is_some()) {
        return;
    }
    let default = crate::bindings::ActiveBindings::default();
    let b = bindings.as_deref().unwrap_or(&default);
    let now = time.as_ref().map_or(0.0, |t| t.elapsed_secs_f64());
    let mut pad = camera_pads(pads.iter(), b);
    // The console's stick (C6): one more pad, the same path.
    if let Some(mut f) = feed {
        if f.active(now) {
            let s = ocw_client::camera_stick::shape(f.x, f.y);
            if s.0.hypot(s.1) >= pad.look.0.hypot(pad.look.1).max(pad.zoom.abs()) {
                pad.zoom_held = f.zoom;
                (pad.look, pad.zoom) = if f.zoom { ((0.0, 0.0), s.1) } else { (s, 0.0) };
            }
            pad.pad_used = true;
        }
        if f.reset {
            pad.reset = true;
            f.reset = false;
        }
    }
    if feel.is_some_and(|f| !f.stick) {
        // The stick is off (a drifting pad): R3 still resets.
        pad.look = (0.0, 0.0);
        pad.zoom = 0.0;
        pad.zoom_held = false;
    }
    let key = keys
        .as_deref()
        .map(|k| camera_keys(k, b))
        .unwrap_or_default();
    if let Some(mut vr) = vr
        && vr.shown
    {
        if pad.reset {
            vr.recentre_now = true;
        }
        return;
    }
    input.look(pad.look);
    input.look(key.look);
    input.zoom(pad.zoom);
    input.zoom(key.zoom);
    input.0.zoom_held |= pad.zoom_held;
    input.0.reset |= pad.reset;
    // The active device for the HUD's hint.
    let keyboard = keys
        .as_deref()
        .is_some_and(|k| k.get_just_pressed().next().is_some());
    if pad.pad_used {
        hint.pad = true;
        if hint.first_until.is_none() && view.as_ref().is_some_and(|v| v.local().is_some()) {
            hint.first_until = Some(now + PAD_HINT_S);
        }
    } else if keyboard {
        hint.pad = false;
    }
    let show = hint.pad || hint.first_until.is_some_and(|t| now < t);
    if let Some(rk) = ride_keys.as_deref_mut()
        && rk.pad_active != show
    {
        rk.pad_active = show;
    }
}

/// The hold of the Select button for [`ocw_client::bindings::HOLD_SELECT`]
/// (spec 3.2.6 Q3): mute all voices after 1 s; a shorter press is the
/// plain `Select` (the microphone), decided on release – not when Select
/// was part of the unicorn's chord (Select + North / West).
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct SelectHold {
    held_s: Option<f64>,
    fired: bool,
    chord: bool,
}

/// What [`SelectHold::step`] decided this frame.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SelectPress {
    /// A short press ended (the button `Select`).
    pub short: bool,
    /// Held for [`ocw_client::bindings::HOLD_S`] (`HoldSelect`).
    pub long: bool,
}

impl SelectHold {
    /// One frame: Select held on any pad, North / West went down, `dt`.
    pub fn step(&mut self, held: bool, chord: bool, dt: f64) -> SelectPress {
        let mut out = SelectPress::default();
        match (held, self.held_s) {
            (true, None) => {
                *self = Self {
                    held_s: Some(0.0),
                    fired: false,
                    chord,
                };
            }
            (true, Some(t)) => {
                let t = t + dt;
                self.held_s = Some(t);
                self.chord |= chord;
                if !self.fired && !self.chord && t >= ocw_client::bindings::HOLD_S {
                    self.fired = true;
                    out.long = true;
                }
            }
            (false, Some(_)) => {
                out.short = !self.fired && !self.chord;
                *self = Self::default();
            }
            (false, None) => {}
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use ocw_client::menu::model::Action;

    #[test]
    fn the_ride_pads_read_throttle_and_stick() {
        let mut pads = RidePads::default();
        let mut pad = Gamepad::default();
        let e = Entity::from_raw_u32(7).unwrap();
        assert_eq!(pads.read([(e, &pad)]), PadRide::default());
        pad.digital_mut().press(GamepadButton::DPadUp);
        let r = pads.read([(e, &pad)]);
        assert!(r.up && r.up_pressed && !r.down_pressed);
        let r = pads.read([(e, &pad)]);
        assert!(r.up && !r.up_pressed, "held");
        pad.digital_mut().release(GamepadButton::DPadUp);
        // D-pad down zooms the navigation map now (spec 3.2 Q6), it no
        // longer stops; the left stick down does.
        pad.digital_mut().press(GamepadButton::DPadDown);
        let r = pads.read([(e, &pad)]);
        assert!(!r.up && !r.down_pressed, "D-pad down is the map's zoom");
        pad.digital_mut().release(GamepadButton::DPadDown);
        pad.analog_mut().set(GamepadAxis::LeftStickY, -0.9);
        let r = pads.read([(e, &pad)]);
        assert!(!r.up && r.down_pressed && r.down, "the stick stops");
        // Held down: the brake holds (with a trainer, pedalling does not
        // release it while it is held).
        let r = pads.read([(e, &pad)]);
        assert!(r.down && !r.down_pressed, "held");
        let t = throttle_keys(&crate::bindings::ActiveBindings::default(), &keys(&[]), &r);
        assert!(t.down_held && !t.down_pressed);
    }

    /// A device whose stick axis rests deflected (reads −1 from its first
    /// frame) is no held "stop": it would take every ↑ back at once
    /// (v9.77). Once seen centred the stick stops as before.
    #[test]
    fn a_stick_resting_deflected_never_holds_stop() {
        let mut pads = RidePads::default();
        let mut pad = Gamepad::default();
        let e = Entity::from_raw_u32(9).unwrap();
        pad.analog_mut().set(GamepadAxis::LeftStickY, -1.0);
        for _ in 0..5 {
            let r = pads.read([(e, &pad)]);
            assert!(!r.down && !r.down_pressed, "{r:?}");
        }
        pad.analog_mut().set(GamepadAxis::LeftStickY, 0.0);
        assert_eq!(pads.read([(e, &pad)]), PadRide::default());
        pad.analog_mut().set(GamepadAxis::LeftStickY, -0.9);
        let r = pads.read([(e, &pad)]);
        assert!(r.down && r.down_pressed, "{r:?}");
    }

    /// Spec 3.2 Q6 (2026-11-19: "yes, the zoom on a d-pad direction"):
    /// D-pad down steps the navigation map's zoom (auto → 1 … 7 → auto),
    /// in a ride and in unicorn flight; the bindings say so.
    #[test]
    fn d_pad_down_steps_the_map_zoom() {
        use crate::bindings::{ActiveBindings, pad_just_pressed};
        use ocw_client::bindings::Action as Bind;
        let b = ActiveBindings::default();
        let mut pad = Gamepad::default();
        assert!(!pad_just_pressed(Some(&b), Bind::MapZoom, [&pad]));
        pad.digital_mut().press(GamepadButton::DPadDown);
        assert!(pad_just_pressed(Some(&b), Bind::MapZoom, [&pad]));
        assert!(!pad_just_pressed(Some(&b), Bind::Stop, [&pad]));
        assert!(Bind::MapZoom.def().in_flight && Bind::Map.def().in_flight);
    }

    fn keys(pressed: &[KeyCode]) -> ButtonInput<KeyCode> {
        let mut k = ButtonInput::default();
        for &key in pressed {
            k.press(key);
        }
        k
    }

    #[test]
    fn keys_map_to_menu_actions() {
        use Action::*;
        let k = |pressed: &[KeyCode], open| {
            let p = keyboard(&keys(pressed));
            actions(&p, p.tapped + p.step, open)
        };
        // Closed: Esc opens, nothing else does anything (ride keys).
        assert_eq!(k(&[KeyCode::Escape], false), [Open]);
        assert!(k(&[KeyCode::Enter, KeyCode::ArrowUp, KeyCode::KeyA], false).is_empty());
        // Open.
        assert_eq!(k(&[KeyCode::ArrowDown], true), [Down]);
        assert_eq!(k(&[KeyCode::ArrowUp], true), [Up]);
        assert_eq!(k(&[KeyCode::Tab], true), [Down]);
        assert_eq!(k(&[KeyCode::ShiftLeft, KeyCode::Tab], true), [Up]);
        assert_eq!(k(&[KeyCode::Enter], true), [Confirm]);
        assert_eq!(k(&[KeyCode::NumpadEnter], true), [Confirm]);
        assert_eq!(k(&[KeyCode::Space], true), [Confirm]);
        assert_eq!(k(&[KeyCode::Escape], true), [Back]);
        assert_eq!(k(&[KeyCode::Backspace], true), [Back]);
        assert_eq!(k(&[KeyCode::ArrowLeft], true), [Left]);
        assert_eq!(k(&[KeyCode::ArrowRight], true), [Right]);
        // Shift: fine steps (the calendar's time stepper, spec 9J).
        assert_eq!(
            k(&[KeyCode::ShiftLeft, KeyCode::ArrowRight], true),
            [Fine(1)]
        );
        assert_eq!(
            k(&[KeyCode::ShiftRight, KeyCode::ArrowLeft], true),
            [Fine(-1)]
        );
        assert_eq!(k(&[KeyCode::KeyQ], true), [TabPrev]);
        assert_eq!(k(&[KeyCode::PageDown], true), [TabNext]);
        assert!(
            k(&[KeyCode::KeyE], false).is_empty(),
            "a ride key when closed"
        );
        // Ride keys do nothing in the menu.
        for key in [KeyCode::KeyA, KeyCode::KeyR, KeyCode::KeyV, KeyCode::KeyU] {
            assert!(k(&[key], true).is_empty(), "{key:?}");
        }
    }

    // ------------------------------------------ the camera (spec 3.2.6)

    use ocw_render::camera::{CameraInput, CameraOrbit, OrbitControl};
    use ocw_render::console::{ConsoleCorePlugin, ConsoleState};

    /// The shared camera input on the bindings and the orbit's controller,
    /// 20 ms a frame (keys and pad buttons pressed between frames, as the
    /// other glue tests: no `InputPlugin`).
    fn camera_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(20),
            ))
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<CameraOrbit>()
            .init_resource::<OrbitControl>()
            .add_plugins((
                crate::settings::SettingsPlugin,
                crate::bindings::BindingsPlugin,
            ))
            .add_systems(PostUpdate, ocw_render::camera::orbit_step);
        app.world_mut().resource_mut::<ConsoleState>().permission =
            ocw_render::console::Permission::Dev;
        app.update();
        app
    }

    /// This frame's camera input as `camera_input` writes it (read in
    /// `Update`, before the controller takes it).
    #[derive(Resource, Default)]
    struct Seen(Vec<ocw_client::camera_stick::Input>);

    fn seen(input: Res<CameraInput>, mut s: ResMut<Seen>) {
        s.0.push(input.0);
    }

    fn input_of(app: &mut App) -> ocw_client::camera_stick::Input {
        if !app.world().contains_resource::<Seen>() {
            app.init_resource::<Seen>()
                .add_systems(Update, seen.after(crate::controls::camera_input));
        }
        app.world_mut().resource_mut::<Seen>().0.clear();
        app.update();
        app.world().resource::<Seen>().0[0]
    }

    fn pad_entity(app: &mut App) -> Entity {
        app.world_mut().spawn(Gamepad::default()).id()
    }

    fn with_pad<R>(app: &mut App, e: Entity, f: impl FnOnce(&mut Gamepad) -> R) {
        f(&mut app.world_mut().get_mut::<Gamepad>(e).expect("a pad"));
    }

    fn deg(app: &App) -> f32 {
        ocw_client::camera_stick::short_way(app.world().resource::<CameraOrbit>().yaw, 0.0)
            .abs()
            .to_degrees()
    }

    fn settle_keys(app: &mut App) {
        let mut k = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        k.release_all();
        k.clear();
    }

    /// The mapping table (spec 3.2.6 C2): every input → its camera input.
    #[test]
    fn the_camera_mapping_table() {
        let mut app = camera_app();
        let p = pad_entity(&mut app);
        // Right stick: right looks right, up looks up (shaped: full at 0.95).
        with_pad(&mut app, p, |g| {
            g.analog_mut().set(GamepadAxis::RightStickX, 0.96)
        });
        let i = input_of(&mut app);
        assert!((i.look.0 - 1.0).abs() < 1e-4 && i.look.1 == 0.0, "{i:?}");
        with_pad(&mut app, p, |g| {
            g.analog_mut().set(GamepadAxis::RightStickX, 0.0);
            g.analog_mut().set(GamepadAxis::RightStickY, 1.0);
        });
        assert!((input_of(&mut app).look.1 - 1.0).abs() < 1e-4);
        // Inside the dead zone: nothing.
        with_pad(&mut app, p, |g| {
            g.analog_mut().set(GamepadAxis::RightStickY, 0.1)
        });
        assert_eq!(input_of(&mut app).look, (0.0, 0.0));
        // LB + up: closer, the look held still.
        with_pad(&mut app, p, |g| {
            g.analog_mut().set(GamepadAxis::RightStickY, 1.0);
            g.digital_mut().press(GamepadButton::LeftTrigger);
        });
        let i = input_of(&mut app);
        assert!(
            i.zoom_held && (i.zoom - 1.0).abs() < 1e-4 && i.look == (0.0, 0.0),
            "{i:?}"
        );
        with_pad(&mut app, p, |g| {
            g.analog_mut().set(GamepadAxis::RightStickY, 0.0);
            g.digital_mut().release(GamepadButton::LeftTrigger);
            g.digital_mut().clear();
        });
        // R3: the reset.
        with_pad(&mut app, p, |g| {
            g.digital_mut().press(GamepadButton::RightThumb)
        });
        assert!(input_of(&mut app).reset);
        with_pad(&mut app, p, |g| {
            g.digital_mut().release(GamepadButton::RightThumb);
            g.digital_mut().clear();
        });
        // Shift + arrows: full deflection; + / −: the zoom.
        for (keys, look, zoom) in [
            (
                &[KeyCode::ShiftLeft, KeyCode::ArrowLeft][..],
                (-1.0, 0.0),
                0.0,
            ),
            (
                &[KeyCode::ShiftRight, KeyCode::ArrowRight][..],
                (1.0, 0.0),
                0.0,
            ),
            (&[KeyCode::ShiftLeft, KeyCode::ArrowUp][..], (0.0, 1.0), 0.0),
            (
                &[KeyCode::ShiftLeft, KeyCode::ArrowDown][..],
                (0.0, -1.0),
                0.0,
            ),
            (&[KeyCode::Equal][..], (0.0, 0.0), 1.0),
            (&[KeyCode::NumpadAdd][..], (0.0, 0.0), 1.0),
            (&[KeyCode::Minus][..], (0.0, 0.0), -1.0),
            (&[KeyCode::NumpadSubtract][..], (0.0, 0.0), -1.0),
            // The plain arrows steer and set the power: no camera.
            (&[KeyCode::ArrowLeft][..], (0.0, 0.0), 0.0),
        ] {
            settle_keys(&mut app);
            for k in keys {
                app.world_mut()
                    .resource_mut::<ButtonInput<KeyCode>>()
                    .press(*k);
            }
            let i = input_of(&mut app);
            assert_eq!((i.look, i.zoom), (look, zoom), "{keys:?}");
        }
        settle_keys(&mut app);
        // C: the reset (the camera key, through `orbit_input` in the app).
        let b = app
            .world()
            .resource::<crate::bindings::ActiveBindings>()
            .clone();
        assert_eq!(b.key(ocw_client::bindings::Action::Camera), "C");
        assert_eq!(b.pad(ocw_client::bindings::Action::Camera), "R3");
    }

    /// Shift + ← orbits and neither steers nor changes the power (spec
    /// 3.2.6 Q4); ← alone steers.
    #[test]
    fn shift_arrows_orbit_and_do_not_steer() {
        use ocw_client::bindings::Action;
        let b = crate::bindings::ActiveBindings::default();
        let k = keys(&[KeyCode::ShiftLeft, KeyCode::ArrowLeft]);
        assert!(!b.key_pressed(Action::SteerLeft, &k));
        assert!(camera_keys(&k, &b).look == (-1.0, 0.0));
        let k = keys(&[KeyCode::ShiftLeft, KeyCode::ArrowUp]);
        let t = throttle_keys(&b, &k, &PadRide::default());
        assert!(!t.up_pressed && !t.up_held, "no power change");
        let k = keys(&[KeyCode::ArrowLeft]);
        assert!(b.key_pressed(Action::SteerLeft, &k));
        assert_eq!(camera_keys(&k, &b).look, (0.0, 0.0));
        // A key bound to an action is that action's, not the zoom.
        let mut bound = ocw_client::bindings::Bindings::default();
        bound.set(Action::Map, ocw_client::bindings::Device::Key, "Equal");
        let bound = crate::bindings::ActiveBindings(bound);
        assert_eq!(camera_keys(&keys(&[KeyCode::Equal]), &bound).zoom, 0.0);
    }

    /// Several pads: the right stick with the largest deflection orbits,
    /// the LB of that same pad zooms, any pad's R3 resets.
    #[test]
    fn several_pads_the_largest_stick_its_lb_any_r3() {
        let b = crate::bindings::ActiveBindings::default();
        let mut a = Gamepad::default();
        let mut c = Gamepad::default();
        a.analog_mut().set(GamepadAxis::RightStickX, 0.5);
        c.analog_mut().set(GamepadAxis::RightStickX, -0.9);
        let f = camera_pads([&a, &c], &b);
        assert!(f.look.0 < -0.5, "{f:?}");
        // LB on the other pad: no zoom.
        a.digital_mut().press(GamepadButton::LeftTrigger);
        let f = camera_pads([&a, &c], &b);
        assert!(!f.zoom_held && f.zoom == 0.0 && f.look.0 < -0.5, "{f:?}");
        // LB on the looking pad: its Y zooms.
        c.digital_mut().press(GamepadButton::LeftTrigger);
        c.analog_mut().set(GamepadAxis::RightStickX, 0.0);
        c.analog_mut().set(GamepadAxis::RightStickY, -0.9);
        let f = camera_pads([&a, &c], &b);
        assert!(
            f.zoom_held && f.zoom < -0.5 && f.look == (0.0, 0.0),
            "{f:?}"
        );
        a.digital_mut().press(GamepadButton::RightThumb);
        assert!(camera_pads([&a, &c], &b).reset, "any pad's R3");
    }

    /// `controls.camera_stick off`, the menu open, unicorn flight: the
    /// stick does not orbit.
    #[test]
    fn the_stick_off_the_menu_and_flight_do_not_orbit() {
        let push = |app: &mut App, p: Entity| {
            with_pad(app, p, |g| {
                g.analog_mut().set(GamepadAxis::RightStickX, 1.0)
            });
            for _ in 0..25 {
                app.update();
            }
            with_pad(app, p, |g| {
                g.analog_mut().set(GamepadAxis::RightStickX, 0.0)
            });
            app.update();
        };
        let mut app = camera_app();
        let p = pad_entity(&mut app);
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("set controls.camera_stick off");
        app.update();
        push(&mut app, p);
        assert!(deg(&app) < 1e-3, "off: {}", deg(&app));
        let mut app = camera_app();
        let p = pad_entity(&mut app);
        app.insert_resource(ocw_render::menu::InputContext::Menu);
        push(&mut app, p);
        assert!(deg(&app) < 1e-3, "menu: {}", deg(&app));
        let mut app = camera_app();
        let p = pad_entity(&mut app);
        push(&mut app, p);
        assert!(deg(&app) > 60.0, "riding: {}", deg(&app));
    }

    /// The camera inputs of the shared glue (pads and keys), for the
    /// *Reset camera view after* tests.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum CamIn {
        /// The right stick's look.
        Stick,
        /// LB + the right stick: the zoom.
        StickZoom,
        /// Shift + →.
        ShiftArrow,
        /// The key − (the zoom out).
        Minus,
    }

    fn cam_in(app: &mut App, pad: Entity, i: CamIn, on: bool) {
        let v = if on { 1.0 } else { 0.0 };
        match i {
            CamIn::Stick => with_pad(app, pad, |g| {
                g.analog_mut().set(GamepadAxis::RightStickX, v)
            }),
            CamIn::StickZoom => with_pad(app, pad, |g| {
                g.analog_mut().set(GamepadAxis::RightStickY, v);
                if on {
                    g.digital_mut().press(GamepadButton::LeftTrigger);
                } else {
                    g.digital_mut().release(GamepadButton::LeftTrigger);
                    g.digital_mut().clear();
                }
            }),
            CamIn::ShiftArrow | CamIn::Minus if !on => settle_keys(app),
            CamIn::ShiftArrow => {
                let mut k = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                k.press(KeyCode::ShiftLeft);
                k.press(KeyCode::ArrowRight);
            }
            CamIn::Minus => app
                .world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(KeyCode::Minus),
        }
    }

    fn near_orbit(a: CameraOrbit, b: CameraOrbit) -> bool {
        ocw_client::camera_stick::short_way(a.yaw, b.yaw).abs() < 1e-3
            && (a.pitch - b.pitch).abs() < 1e-3
            && (a.distance - b.distance).abs() < 1e-2
    }

    /// One camera input for 0.2 s, then the rule of *Reset camera view
    /// after* through the glue (input → `camera_input` → `orbit_step`):
    /// with `2s` the orbit stays until exactly 2 s after the last input,
    /// then eases home (direction and zoom); with `never` it stays.
    fn reset_rule(i: CamIn, after: &str, stick: &str) {
        let mut app = camera_app();
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue(format!("set controls.camera_reset_after {after}"));
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue(format!("set controls.camera_stick {stick}"));
        app.update();
        app.update();
        let p = pad_entity(&mut app);
        let home = CameraOrbit::default();
        cam_in(&mut app, p, i, true);
        for _ in 0..10 {
            app.update();
        }
        cam_in(&mut app, p, i, false);
        // The ramps run out within 0.6 s; at 1 s the orbit is still.
        for _ in 0..50 {
            app.update();
        }
        let moved = *app.world().resource::<CameraOrbit>();
        let what = format!("{i:?}, {after}, stick {stick}: {moved:?}");
        assert!(!near_orbit(moved, home), "moved: {what}");
        // 99 idle frames of 20 ms (1.98 s): still there.
        for _ in 0..49 {
            app.update();
        }
        assert_eq!(*app.world().resource::<CameraOrbit>(), moved, "{what}");
        // 2.0 s: the reset starts; home 1 s later.
        for _ in 0..51 {
            app.update();
        }
        let o = *app.world().resource::<CameraOrbit>();
        if after == "never" {
            assert_eq!(o, moved, "never: {what}");
        } else {
            assert!(near_orbit(o, home), "{what}: {o:?}");
        }
    }

    /// Every camera input of the glue – the stick's look and LB zoom,
    /// Shift + arrows, + / − – follows the same rule of *Reset camera view
    /// after* (spec 3.2.6, decided 2026-12-16; the mouse's drag and wheel
    /// in `ocw_render::camera`, the fingers in `crate::touch`).
    #[test]
    fn every_camera_input_follows_reset_camera_view_after() {
        for i in [
            CamIn::Stick,
            CamIn::StickZoom,
            CamIn::ShiftArrow,
            CamIn::Minus,
        ] {
            for after in ["2s", "never"] {
                reset_rule(i, after, "orbit");
            }
        }
    }

    /// The bug found on 2026-12-16: `controls.camera_stick off` (for a
    /// drifting pad) turned Shift + arrows and + / − off too – the switch
    /// was applied to the whole camera input in `orbit_step` – so the keys
    /// neither orbited nor restarted the timer, while the mouse and the
    /// fingers did. Now only the pad's stick is off.
    #[test]
    fn the_stick_off_leaves_the_keys_and_their_timer() {
        for i in [CamIn::ShiftArrow, CamIn::Minus] {
            reset_rule(i, "2s", "off");
            reset_rule(i, "never", "off");
        }
        // The stick itself is off.
        let mut app = camera_app();
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("set controls.camera_stick off");
        app.update();
        app.update();
        let p = pad_entity(&mut app);
        for i in [CamIn::Stick, CamIn::StickZoom] {
            cam_in(&mut app, p, i, true);
            for _ in 0..10 {
                app.update();
            }
            cam_in(&mut app, p, i, false);
            app.update();
            assert_eq!(
                *app.world().resource::<CameraOrbit>(),
                CameraOrbit::default(),
                "{i:?}"
            );
        }
    }

    /// The headless ride test of spec 3.2.6 C6 with an injected pad: full
    /// right for 1 s → yaw ≈ 180° (less the ramp's lag), released → still
    /// there at 2.4 s; with *Reset camera view after* `2s` home within
    /// 0.5° by 4.1 s (2 s wait, 1.0 s ease); with `never` (the default)
    /// still there at 5.5 s; R3 → home in 0.4 s. The console's
    /// `camera.stick` takes the same path.
    #[test]
    fn a_pad_turns_the_camera_and_it_resets_after_the_setting() {
        for stay in [false, true] {
            let mut app = camera_app();
            if !stay {
                app.world_mut()
                    .resource_mut::<ConsoleState>()
                    .queue("set controls.camera_reset_after 2s");
                app.update();
            }
            let p = pad_entity(&mut app);
            with_pad(&mut app, p, |g| {
                g.analog_mut().set(GamepadAxis::RightStickX, 1.0)
            });
            for _ in 0..50 {
                app.update();
            }
            with_pad(&mut app, p, |g| {
                g.analog_mut().set(GamepadAxis::RightStickX, 0.0)
            });
            let at_1s = deg(&app);
            assert!((at_1s - 165.6).abs() < 3.0, "≈ 180° less the ramp: {at_1s}");
            // The ramp's tail (0.05 s) runs out within a few frames.
            for _ in 0..15 {
                app.update();
            }
            let settled = deg(&app);
            assert!(settled > at_1s && settled < at_1s + 10.0, "{settled}");
            for _ in 0..55 {
                app.update();
            }
            assert!(
                (deg(&app) - settled).abs() < 0.5,
                "still there at 2.4 s: {}",
                deg(&app)
            );
            for _ in 0..29 {
                app.update();
            }
            assert!(
                (deg(&app) - settled).abs() < 0.5,
                "still there at 2.98 s: {}",
                deg(&app)
            );
            for _ in 0..56 {
                app.update();
            }
            if stay {
                for _ in 0..70 {
                    app.update();
                }
                assert!((deg(&app) - settled).abs() < 0.5, "stay: {}", deg(&app));
                // R3 → home in 0.4 s.
                with_pad(&mut app, p, |g| {
                    g.digital_mut().press(GamepadButton::RightThumb)
                });
                app.update();
                with_pad(&mut app, p, |g| {
                    g.digital_mut().release(GamepadButton::RightThumb);
                    g.digital_mut().clear();
                });
                for _ in 0..20 {
                    app.update();
                }
                assert!(deg(&app) < 0.5, "R3: {}", deg(&app));
                let o = *app.world().resource::<CameraOrbit>();
                assert!((o.distance - CameraOrbit::default().distance).abs() < 1e-3);
            } else {
                assert!(deg(&app) < 0.5, "home by 4.1 s: {}", deg(&app));
            }
        }
        // The console's stick (scenes): the same path.
        let mut app = camera_app();
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("camera.stick 1 0 0.5");
        for _ in 0..26 {
            app.update();
        }
        let d = deg(&app);
        assert!((d - (90.0 - 14.4)).abs() < 4.0, "{d}");
        for _ in 0..10 {
            app.update();
        }
        assert!((deg(&app) - d).abs() < 10.0, "released after 0.5 s");
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue("camera.stick --reset");
        for _ in 0..25 {
            app.update();
        }
        assert!(deg(&app) < 0.5);
    }

    /// VR (spec 3.2.6 C7, Q5): while a headset shows the ride a pad's
    /// right stick changes nothing, R3 recentres the view.
    #[test]
    fn in_vr_the_stick_does_nothing_and_r3_recentres() {
        let mut app = camera_app();
        app.insert_resource(ocw_render::vr::VrSession {
            shown: true,
            ..Default::default()
        });
        let p = pad_entity(&mut app);
        with_pad(&mut app, p, |g| {
            g.analog_mut().set(GamepadAxis::RightStickX, 1.0);
            g.analog_mut().set(GamepadAxis::RightStickY, 1.0);
        });
        for _ in 0..30 {
            app.update();
        }
        assert_eq!(
            *app.world().resource::<CameraOrbit>(),
            CameraOrbit::default()
        );
        assert!(
            !app.world()
                .resource::<ocw_render::vr::VrSession>()
                .recentre_now
        );
        with_pad(&mut app, p, |g| {
            g.digital_mut().press(GamepadButton::RightThumb)
        });
        app.update();
        assert!(
            app.world()
                .resource::<ocw_render::vr::VrSession>()
                .recentre_now
        );
        assert_eq!(
            *app.world().resource::<CameraOrbit>(),
            CameraOrbit::default()
        );
    }

    /// Select held 1 s mutes the voices, a short press is the microphone
    /// (decided on release), a chord with North / West neither (spec 3.2.6
    /// Q3).
    #[test]
    fn select_short_is_the_mic_and_held_one_second_the_voices() {
        let mut h = SelectHold::default();
        let dt = 0.02;
        assert_eq!(h.step(true, false, dt), SelectPress::default());
        for _ in 0..10 {
            assert_eq!(h.step(true, false, dt), SelectPress::default());
        }
        assert!(h.step(false, false, dt).short, "a short press");
        let mut long = 0;
        for _ in 0..60 {
            long += usize::from(h.step(true, false, dt).long);
        }
        assert_eq!(long, 1, "once, at 1 s");
        assert_eq!(
            h.step(false, false, dt),
            SelectPress::default(),
            "no mic after"
        );
        h.step(true, false, dt);
        h.step(true, true, dt);
        for _ in 0..60 {
            assert!(!h.step(true, false, dt).long);
        }
        assert_eq!(h.step(false, false, dt), SelectPress::default(), "a chord");
        // Through the shared voice hotkeys with the default bindings.
        let b = crate::bindings::ActiveBindings::default();
        let mut pad = Gamepad::default();
        let mut hold = SelectHold::default();
        let mut toggles = Vec::new();
        pad.digital_mut().press(GamepadButton::Select);
        for _ in 0..60 {
            toggles.extend(crate::bindings::voice_toggles(
                Some(&b),
                None,
                [&pad],
                &mut hold,
                dt,
                false,
            ));
            pad.digital_mut().clear();
        }
        pad.digital_mut().release(GamepadButton::Select);
        toggles.extend(crate::bindings::voice_toggles(
            Some(&b),
            None,
            [&pad],
            &mut hold,
            dt,
            false,
        ));
        assert_eq!(toggles, [ocw_voice::hotkeys::Toggle::Speaker]);
        pad.digital_mut().clear();
        pad.digital_mut().press(GamepadButton::Select);
        let t = crate::bindings::voice_toggles(Some(&b), None, [&pad], &mut hold, dt, false);
        assert!(t.is_empty(), "decided on release");
        pad.digital_mut().release(GamepadButton::Select);
        let t = crate::bindings::voice_toggles(Some(&b), None, [&pad], &mut hold, dt, false);
        assert_eq!(t, [ocw_voice::hotkeys::Toggle::Mic]);
        // Select was held for the line of a planned ride: no microphone.
        for (down, line) in [(true, false), (true, true), (false, false)] {
            pad.digital_mut().clear();
            if down {
                pad.digital_mut().press(GamepadButton::Select);
            } else {
                pad.digital_mut().release(GamepadButton::Select);
            }
            let t = crate::bindings::voice_toggles(Some(&b), None, [&pad], &mut hold, dt, line);
            assert!(t.is_empty(), "{t:?}");
        }
    }
    #[test]
    fn a_gamepad_entity_reads_its_buttons() {
        let mut pad = Gamepad::default();
        pad.digital_mut().press(GamepadButton::Start);
        let p = pressed(None, [&pad], false);
        assert!(p.start);
        assert_eq!(actions(&p, 0, false), [Action::Open]);
        assert_eq!(pad_state(&pad, false).stick_y, 0.0);
    }

    /// M9: Confirm and Back swapped (a Nintendo layout).
    #[test]
    fn confirm_and_back_can_be_swapped() {
        let mut pad = Gamepad::default();
        pad.digital_mut().press(GamepadButton::East);
        let p = pressed(None, [&pad], false);
        assert_eq!(actions(&p, 0, true), [Action::Back]);
        let p = pressed(None, [&pad], true);
        assert_eq!(actions(&p, 0, true), [Action::Confirm]);
        let mut pad = Gamepad::default();
        pad.digital_mut().press(GamepadButton::South);
        assert_eq!(
            actions(&pressed(None, [&pad], true), 0, true),
            [Action::Back]
        );
    }
}
