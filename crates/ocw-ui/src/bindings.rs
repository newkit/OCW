//! Key and button rebinding in both apps (spec §3.2.1 M9): the bindings
//! of the settings (`keys.*`, `pad.*`, `ocw_client::bindings`) as Bevy
//! keys and buttons ([`ActiveBindings`], read by the apps' ride input),
//! the capture of a new key or button for the menu's binding rows
//! ([`BindCapture`], `bind --capture ID`) and the console command
//! `bind`.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use clap::{Arg, ArgAction, Command};
use ocw_client::bindings::{
    ACTIONS, Action, Bindings, Device, KEY_CHOICES, key_label, pad_label, pad_name, parse_keys,
};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};

use crate::Platform;
use crate::settings::UserSettings;

/// Key names (as in `KEY_CHOICES`, without `Shift+`) and Bevy's keys.
const KEYS: &[(&str, KeyCode)] = &[
    ("A", KeyCode::KeyA),
    ("B", KeyCode::KeyB),
    ("C", KeyCode::KeyC),
    ("D", KeyCode::KeyD),
    ("E", KeyCode::KeyE),
    ("F", KeyCode::KeyF),
    ("G", KeyCode::KeyG),
    ("H", KeyCode::KeyH),
    ("I", KeyCode::KeyI),
    ("J", KeyCode::KeyJ),
    ("K", KeyCode::KeyK),
    ("L", KeyCode::KeyL),
    ("M", KeyCode::KeyM),
    ("N", KeyCode::KeyN),
    ("O", KeyCode::KeyO),
    ("P", KeyCode::KeyP),
    ("Q", KeyCode::KeyQ),
    ("R", KeyCode::KeyR),
    ("S", KeyCode::KeyS),
    ("T", KeyCode::KeyT),
    ("U", KeyCode::KeyU),
    ("V", KeyCode::KeyV),
    ("W", KeyCode::KeyW),
    ("X", KeyCode::KeyX),
    ("Y", KeyCode::KeyY),
    ("Z", KeyCode::KeyZ),
    ("0", KeyCode::Digit0),
    ("1", KeyCode::Digit1),
    ("2", KeyCode::Digit2),
    ("3", KeyCode::Digit3),
    ("4", KeyCode::Digit4),
    ("5", KeyCode::Digit5),
    ("6", KeyCode::Digit6),
    ("7", KeyCode::Digit7),
    ("8", KeyCode::Digit8),
    ("9", KeyCode::Digit9),
    ("F1", KeyCode::F1),
    ("F2", KeyCode::F2),
    ("F3", KeyCode::F3),
    ("F4", KeyCode::F4),
    ("F5", KeyCode::F5),
    ("F6", KeyCode::F6),
    ("F7", KeyCode::F7),
    ("F8", KeyCode::F8),
    ("F9", KeyCode::F9),
    ("F10", KeyCode::F10),
    ("F11", KeyCode::F11),
    ("Up", KeyCode::ArrowUp),
    ("Down", KeyCode::ArrowDown),
    ("Left", KeyCode::ArrowLeft),
    ("Right", KeyCode::ArrowRight),
    ("PageUp", KeyCode::PageUp),
    ("PageDown", KeyCode::PageDown),
    ("Home", KeyCode::Home),
    ("End", KeyCode::End),
    ("Insert", KeyCode::Insert),
    ("Delete", KeyCode::Delete),
    ("Space", KeyCode::Space),
    ("Enter", KeyCode::Enter),
    ("Tab", KeyCode::Tab),
    ("Backspace", KeyCode::Backspace),
    ("Num0", KeyCode::Numpad0),
    ("Num1", KeyCode::Numpad1),
    ("Num2", KeyCode::Numpad2),
    ("Num3", KeyCode::Numpad3),
    ("Num4", KeyCode::Numpad4),
    ("Num5", KeyCode::Numpad5),
    ("Num6", KeyCode::Numpad6),
    ("Num7", KeyCode::Numpad7),
    ("Num8", KeyCode::Numpad8),
    ("Num9", KeyCode::Numpad9),
    ("Num+", KeyCode::NumpadAdd),
    ("Num-", KeyCode::NumpadSubtract),
    ("Num*", KeyCode::NumpadMultiply),
    ("Num/", KeyCode::NumpadDivide),
    ("Num.", KeyCode::NumpadDecimal),
    ("NumEnter", KeyCode::NumpadEnter),
    ("Minus", KeyCode::Minus),
    ("Equal", KeyCode::Equal),
    ("BracketLeft", KeyCode::BracketLeft),
    ("BracketRight", KeyCode::BracketRight),
    ("Semicolon", KeyCode::Semicolon),
    ("Quote", KeyCode::Quote),
    ("Comma", KeyCode::Comma),
    ("Period", KeyCode::Period),
    ("Slash", KeyCode::Slash),
    ("Backslash", KeyCode::Backslash),
];

const PADS: &[(&str, GamepadButton)] = &[
    ("South", GamepadButton::South),
    ("East", GamepadButton::East),
    ("North", GamepadButton::North),
    ("West", GamepadButton::West),
    ("LB", GamepadButton::LeftTrigger),
    ("RB", GamepadButton::RightTrigger),
    ("Select", GamepadButton::Select),
    ("L3", GamepadButton::LeftThumb),
    ("R3", GamepadButton::RightThumb),
    ("DPadUp", GamepadButton::DPadUp),
    ("DPadDown", GamepadButton::DPadDown),
    ("DPadLeft", GamepadButton::DPadLeft),
    ("DPadRight", GamepadButton::DPadRight),
];

/// Bevy's key of a key name (`Shift+` dropped); `None`: "none".
pub fn key_code(name: &str) -> Option<KeyCode> {
    let base = name.strip_prefix("Shift+").unwrap_or(name);
    KEYS.iter().find(|(n, _)| *n == base).map(|(_, k)| *k)
}

/// The name of a Bevy key (`None`: not bindable).
pub fn key_name_of(code: KeyCode) -> Option<&'static str> {
    KEYS.iter().find(|(_, k)| *k == code).map(|(n, _)| *n)
}

pub fn pad_button(name: &str) -> Option<GamepadButton> {
    PADS.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}

pub fn pad_name_of(b: GamepadButton) -> Option<&'static str> {
    PADS.iter().find(|(_, x)| *x == b).map(|(n, _)| *n)
}

fn shift(keys: &ButtonInput<KeyCode>) -> bool {
    keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight])
}

/// The bindings in effect (from the settings, refreshed when they change).
#[derive(Resource, Debug, Clone, Default, PartialEq, Deref)]
pub struct ActiveBindings(pub Bindings);

impl ActiveBindings {
    fn key_fires(&self, a: Action, keys: &ButtonInput<KeyCode>, just: bool) -> bool {
        self.0.key_fires(
            a,
            |n| {
                key_code(n).is_some_and(|k| {
                    if just {
                        keys.just_pressed(k)
                    } else {
                        keys.pressed(k)
                    }
                })
            },
            shift(keys),
        )
    }

    /// The action's key went down this frame.
    pub fn key_just_pressed(&self, a: Action, keys: &ButtonInput<KeyCode>) -> bool {
        self.key_fires(a, keys, true)
    }

    /// The action's key is held.
    pub fn key_pressed(&self, a: Action, keys: &ButtonInput<KeyCode>) -> bool {
        self.key_fires(a, keys, false)
    }

    /// The action's button went down on any pad this frame.
    pub fn pad_just_pressed<'a>(
        &self,
        a: Action,
        pads: impl IntoIterator<Item = &'a Gamepad>,
    ) -> bool {
        pad_button(self.0.pad(a)).is_some_and(|b| pads.into_iter().any(|p| p.just_pressed(b)))
    }

    /// The action's button is held on any pad.
    pub fn pad_pressed<'a>(&self, a: Action, pads: impl IntoIterator<Item = &'a Gamepad>) -> bool {
        pad_button(self.0.pad(a)).is_some_and(|b| pads.into_iter().any(|p| p.pressed(b)))
    }

    /// Key or button went down this frame.
    pub fn just_pressed<'a>(
        &self,
        a: Action,
        keys: &ButtonInput<KeyCode>,
        pads: impl IntoIterator<Item = &'a Gamepad>,
    ) -> bool {
        self.key_just_pressed(a, keys) || self.pad_just_pressed(a, pads)
    }

    /// Key or button held.
    pub fn pressed<'a>(
        &self,
        a: Action,
        keys: &ButtonInput<KeyCode>,
        pads: impl IntoIterator<Item = &'a Gamepad>,
    ) -> bool {
        self.key_pressed(a, keys) || self.pad_pressed(a, pads)
    }
}

/// A bindable action's input, read from its key **and** its pad button
/// (spec 3.2.5: a binding works exactly like the key) – the one way the
/// apps' action systems read an action, so a new action cannot forget
/// the pad again (11.4.3 T2: before v7.89 the camera reset, unicorn
/// mode, video, fullscreen and restart read only the key; the test
/// `no_action_system_reads_only_the_key` scans the sources). Without
/// inserted bindings the defaults count, without a keyboard the pads
/// alone.
#[derive(SystemParam)]
pub struct ActionInput<'w, 's> {
    keys: Option<Res<'w, ButtonInput<KeyCode>>>,
    pads: Query<'w, 's, &'static Gamepad>,
    bindings: Option<Res<'w, ActiveBindings>>,
}

impl ActionInput<'_, '_> {
    /// `a`'s key or pad button went down this frame.
    pub fn just_pressed(&self, a: Action) -> bool {
        action_just_pressed(
            self.bindings.as_deref(),
            a,
            self.keys.as_deref(),
            self.pads.iter(),
        )
    }
}

/// [`ActionInput::just_pressed`] for code without the system parameter.
pub fn action_just_pressed<'a>(
    b: Option<&ActiveBindings>,
    a: Action,
    keys: Option<&ButtonInput<KeyCode>>,
    pads: impl IntoIterator<Item = &'a Gamepad>,
) -> bool {
    keys.is_some_and(|k| key_just_pressed(b, a, k)) || pad_just_pressed(b, a, pads)
}

/// [`ActionInput::just_pressed`] in an exclusive system.
pub fn world_just_pressed(world: &mut World, a: Action) -> bool {
    let mut q = world.query::<&Gamepad>();
    let pads: Vec<&Gamepad> = q.iter(world).collect();
    action_just_pressed(
        world.get_resource::<ActiveBindings>(),
        a,
        world.get_resource::<ButtonInput<KeyCode>>(),
        pads,
    )
}

/// Whether `a`'s key went down this frame, with `b` or (none inserted)
/// the default bindings. Only the key: an action's system reads
/// [`ActionInput`].
pub(crate) fn key_just_pressed(
    b: Option<&ActiveBindings>,
    a: Action,
    keys: &ButtonInput<KeyCode>,
) -> bool {
    match b {
        Some(b) => b.key_just_pressed(a, keys),
        None => ActiveBindings::default().key_just_pressed(a, keys),
    }
}

/// Whether `a`'s pad button went down this frame on any pad.
pub(crate) fn pad_just_pressed<'a>(
    b: Option<&ActiveBindings>,
    a: Action,
    pads: impl IntoIterator<Item = &'a Gamepad>,
) -> bool {
    match b {
        Some(b) => b.pad_just_pressed(a, pads),
        None => ActiveBindings::default().pad_just_pressed(a, pads),
    }
}

/// The voice hotkeys of this frame (spec §2.4): the mute toggles of the
/// bound keys and buttons (defaults M / Shift+M, Select / Select held
/// for 1 s – spec 3.2.6 Q3: R3 is the camera's reset now). While an
/// action is on [`ocw_client::bindings::HOLD_SELECT`], a short Select
/// press is decided on its release (`hold`, `dt`: the frame's seconds).
/// `line`: Select was part of a press of its own
/// ([`crate::ride_line::RideLine::chord`]).
pub fn voice_toggles<'a>(
    b: Option<&ActiveBindings>,
    keys: Option<&ButtonInput<KeyCode>>,
    pads: impl IntoIterator<Item = &'a Gamepad>,
    hold: &mut crate::controls::SelectHold,
    dt: f64,
    line: bool,
) -> Vec<ocw_voice::hotkeys::Toggle> {
    use ocw_client::bindings::HOLD_SELECT;
    use ocw_voice::hotkeys::Toggle;
    let default = ActiveBindings::default();
    let bound = b.unwrap_or(&default);
    let pads: Vec<&Gamepad> = pads.into_iter().collect();
    let hold_bound = ACTIONS.iter().any(|d| bound.pad(d.action) == HOLD_SELECT);
    let select = pads.iter().any(|p| p.pressed(GamepadButton::Select));
    let chord = line
        || pads
            .iter()
            .any(|p| p.just_pressed(GamepadButton::North) || p.just_pressed(GamepadButton::West));
    let press = hold.step(select, chord, dt);
    let mut out = Vec::new();
    for (a, t) in [
        (Action::MuteMic, Toggle::Mic),
        (Action::MuteVoices, Toggle::Speaker),
    ] {
        let fired = match bound.pad(a) {
            HOLD_SELECT => press.long || keys.is_some_and(|k| key_just_pressed(b, a, k)),
            "Select" if hold_bound => {
                press.short || keys.is_some_and(|k| key_just_pressed(b, a, k))
            }
            _ => action_just_pressed(b, a, keys, pads.iter().copied()),
        };
        if fired {
            out.push(t);
        }
    }
    out
}

/// The action waiting for its new key or button (the Input mapping
/// page's rows) and what the last capture or reset did (the page's
/// status line until the next one).
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct BindCapture(pub Option<Action>, pub Option<String>);

pub struct BindingsPlugin;

impl Plugin for BindingsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ActiveBindings>()
            .init_resource::<BindCapture>()
            .init_resource::<ocw_render::hud::RideKeys>()
            // The camera with the right stick (spec 3.2.6 C2).
            .init_resource::<ocw_render::camera::CameraInput>()
            .init_resource::<ocw_render::camera::CameraFeel>()
            .init_resource::<crate::controls::PadHint>()
            .add_message::<bevy::input::gamepad::RawGamepadEvent>()
            .add_systems(PreUpdate, refresh)
            // A stick or trigger that rests pushed holds nothing, for
            // everything that reads the pads.
            .add_systems(
                PreUpdate,
                crate::pad_rest::rest_pads.after(bevy::input::InputSystems),
            )
            .add_systems(PostUpdate, crate::power_keys::log_power_keys)
            .add_systems(
                Update,
                (
                    map_keys,
                    camera_reset,
                    // The settings first: a changed `controls.camera_stick`
                    // applies to the stick in the same frame.
                    (crate::controls::camera_feel, crate::controls::camera_input).chain(),
                ),
            );
        register_commands(app);
        crate::controls::register_camera_commands(app);
    }
}

/// What an app does with a shared binding's action (an app that adds
/// the shared menu and its bindings without every ride feature, such as
/// OCW Studio, whose console knows no `set display.map`).
#[derive(Debug, Clone, Copy)]
pub enum ActionUse {
    /// The shared behaviour (the game's console line).
    Shared,
    /// Nothing happens (the app has no such feature).
    Drop,
    /// The app's own function instead, run with the world.
    Run(fn(&mut World)),
}

/// The app's hook for the shared bindings' actions; without it (the game,
/// the browser) every action does what it does in a ride.
#[derive(Resource, Debug, Clone, Copy)]
pub struct BindingHooks {
    pub action: fn(Action) -> ActionUse,
}

impl Default for BindingHooks {
    fn default() -> Self {
        Self {
            action: |_| ActionUse::Shared,
        }
    }
}

/// The navi's next screen (N, a tap on LB, a tap on the navi; spec 3.2
/// H2): 1 → 2 → … → the last → hidden → 1. Hiding and showing it is the
/// saved setting `display.map`.
pub fn next_navi_screen(world: &mut World) {
    use ocw_render::navi_map::ShowMap;
    let visible = world.get_resource_or_init::<ShowMap>().0;
    let now = world
        .get_resource_or_init::<ocw_render::navi_screens::NaviScreens>()
        .press(visible);
    if now != visible {
        world.resource_mut::<ShowMap>().0 = now;
        if let Some(mut c) = world.get_resource_mut::<ocw_render::console::ConsoleState>() {
            c.queue(format!(
                "set display.map {}",
                if now { "on" } else { "off" }
            ));
        }
    }
}

/// LB tapped ([`ocw_client::bindings::TAP_LB`]): down and up within
/// [`ocw_client::bindings::TAP_S`], the right stick at rest and RB up
/// meanwhile (in VR both are the grips: held together they recentre, and
/// a recentre begun and dropped must not change the navi's screen).
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct LbTap {
    held_s: Option<f64>,
    spoilt: bool,
}

impl LbTap {
    /// One frame: LB held on a pad, something used with it (a right stick
    /// off its centre, RB), `dt`.
    pub fn step(&mut self, held: bool, with: bool, dt: f64) -> bool {
        match (held, self.held_s) {
            (true, t) => {
                self.held_s = Some(t.map_or(0.0, |t| t + dt));
                self.spoilt |= with;
                false
            }
            (false, Some(t)) => {
                let tap = !self.spoilt && t <= ocw_client::bindings::TAP_S;
                *self = Self::default();
                tap
            }
            (false, None) => false,
        }
    }
}

/// The navi's keys (spec §3.2 *Navigation map*, H2): N shows its next
/// screen ([`next_navi_screen`]), Z steps the zoom (auto → 1 … 7 → auto); both as settings
/// (`display.map`, `display.map_zoom`), so they are kept. The photo key
/// (P, RB; spec 3.2.5) runs the console's `screenshot`: on the desktop
/// into the activities folder with the HUD's preview, in the browser
/// into the chosen folder or a download (as Captures → Screenshot). Only
/// in the ride ([`ocw_render::menu::ride_input`]: not with the console
/// or the menu open). An app's [`BindingHooks`] may drop them or map
/// them to its own.
#[allow(clippy::too_many_arguments)]
pub fn map_keys(
    keys: Option<Res<ButtonInput<KeyCode>>>,
    hooks: Option<Res<BindingHooks>>,
    mut commands: Commands,
    pads: Query<&Gamepad>,
    bindings: Option<Res<ActiveBindings>>,
    context: Option<Res<ocw_render::menu::InputContext>>,
    zoom: Option<Res<ocw_render::navi_map::MapZoom>>,
    console: Option<ResMut<ocw_render::console::ConsoleState>>,
    (time, mut lb): (Option<Res<Time>>, Local<LbTap>),
) {
    let (Some(keys), Some(mut console)) = (keys, console) else {
        return;
    };
    if !ocw_render::menu::ride_input(context) {
        // LB let go after the menu closed is no tap in the ride.
        *lb = LbTap::default();
        return;
    }
    let b = bindings.as_deref();
    // LB tapped, where an action is on it and none on LB itself.
    let on = |name: &str| {
        let default = ActiveBindings::default();
        let bound = b.unwrap_or(&default);
        ACTIONS
            .iter()
            .find(|d| bound.pad(d.action) == name)
            .map(|d| d.action)
    };
    let tapped = lb.step(
        pads.iter().any(|p| p.pressed(GamepadButton::LeftTrigger)),
        pads.iter().any(|p| {
            p.right_stick().length() > ocw_client::input::STICK_DEAD_ZONE * 2.0
                || p.pressed(GamepadButton::RightTrigger)
        }),
        time.map_or(0.0, |t| t.delta_secs_f64()),
    ) && on("LB").is_none();
    let tapped = tapped.then(|| on(ocw_client::bindings::TAP_LB)).flatten();
    let pressed =
        |a: Action| tapped == Some(a) || action_just_pressed(b, a, Some(&*keys), pads.iter());
    let hook = hooks.map_or(BindingHooks::default().action, |h| h.action);
    // `true`: the shared behaviour.
    let mut shared = |a: Action| {
        if !pressed(a) {
            return false;
        }
        match hook(a) {
            ActionUse::Shared => true,
            ActionUse::Drop => false,
            ActionUse::Run(f) => {
                commands.queue(move |w: &mut World| f(w));
                false
            }
        }
    };
    let next_screen = shared(Action::Map);
    // The echo test page (spec 7.1.14).
    if shared(Action::EchoTest) {
        console.queue("menu echo-test".to_owned());
    }
    if shared(Action::MapZoom) {
        let next = zoom.map(|z| z.0).unwrap_or_default().cycle();
        console.queue(format!("set display.map_zoom {}", next.label()));
    }
    if shared(Action::Photo) {
        console.queue(PHOTO_LINE.to_string());
    }
    if next_screen {
        commands.queue(next_navi_screen);
    }
}

/// The camera reset (C, or its bound key or pad button – R3 by default;
/// spec 3.2.5, 3.2.6): the orbit eased back to its default, in the ride only and not in unicorn flight
/// (there the binding switches to first person: `god`). Runs where the
/// app has the orbit camera (`ocw_render::camera::CameraPlugin`).
pub fn camera_reset(
    input: ActionInput,
    context: Option<Res<ocw_render::menu::InputContext>>,
    view: Option<Res<ocw_render::RideView>>,
    camera: Option<ResMut<ocw_render::camera::CameraInput>>,
) {
    let Some(mut camera) = camera else { return };
    if !ocw_render::menu::ride_input(context)
        || view.is_some_and(|v| v.flight.is_some())
        || !input.just_pressed(Action::Camera)
    {
        return;
    }
    // Eased home over 0.4 s by `ocw_render::camera::orbit_step` (spec
    // 3.2.6); in VR it recentres the view instead (`controls`).
    camera.0.reset = true;
}

/// The console line of the photo key: exactly what `screenshot` does.
pub const PHOTO_LINE: &str = "screenshot";

/// The bindings from the settings (when they changed).
fn refresh(
    settings: Option<Res<UserSettings>>,
    mut active: ResMut<ActiveBindings>,
    mut hud: ResMut<ocw_render::hud::RideKeys>,
    mut voice: Option<ResMut<ocw_render::voice_panel::VoiceKeys>>,
) {
    let Some(s) = settings else { return };
    if !s.is_changed() && !active.is_added() {
        return;
    }
    let b = Bindings::from_settings(&s.settings);
    if active.0 != b || hud.is_added() {
        // The HUD's key lines and the junction fan's hint say the keys
        // in effect (spec 3.2.5).
        let h = b.hud_lines();
        *hud = ocw_render::hud::RideKeys {
            short: h.short,
            route: h.route,
            free: h.free,
            plain: h.plain,
            junction: h.junction,
            pad: h.pad,
            pad_active: hud.pad_active,
        };
        // The voice status panel's hint: the key that turns My voice on.
        if let Some(v) = voice.as_deref_mut() {
            v.mic = match b.first_key(Action::MuteMic) {
                "none" => String::new(),
                k => k.to_owned(),
            };
        }
        active.0 = b;
    }
}

fn desktop(world: &World) -> bool {
    world
        .get_resource::<crate::UiPlatform>()
        .is_none_or(|p| p.0 == Platform::Desktop)
}

/// Sets and saves a binding setting.
fn set(world: &mut World, key: &str, value: &str) -> Result<(), String> {
    let mut us = world.resource_mut::<UserSettings>();
    us.settings.set(key, value)?;
    if let Err(e) = us.save() {
        debug!("{key} not saved: {e}");
    }
    Ok(())
}

/// The menu's capture: the first key or pad button pressed becomes the
/// waiting action's (Esc or Start cancels). Returns whether a capture is
/// waiting (the menu then ignores this frame's input).
pub fn capture(world: &mut World) -> bool {
    let Some(action) = world.get_resource::<BindCapture>().and_then(|c| c.0) else {
        return false;
    };
    let keys = world.get_resource::<ButtonInput<KeyCode>>().cloned();
    let mut q = world.query::<&Gamepad>();
    let pads: Vec<GamepadButton> = q
        .iter(world)
        .flat_map(|p| p.get_just_pressed().copied().collect::<Vec<_>>())
        .collect();
    let cancel = keys
        .as_ref()
        .is_some_and(|k| k.just_pressed(KeyCode::Escape))
        || pads.contains(&GamepadButton::Start);
    let mut done: Option<(Device, String)> = None;
    if !cancel {
        if let Some(k) = &keys
            && let Some(name) = k.get_just_pressed().find_map(|c| key_name_of(*c))
        {
            let shifted = format!("Shift+{name}");
            let name = if shift(k) && KEY_CHOICES.contains(&shifted.as_str()) {
                shifted
            } else {
                name.to_string()
            };
            done = Some((Device::Key, name));
        } else if let Some(name) = pads.iter().find_map(|b| pad_name_of(*b)) {
            done = Some((Device::Pad, name.to_string()));
        }
    }
    if cancel || done.is_some() {
        world.resource_mut::<BindCapture>().0 = None;
        let note = match done {
            Some((device, value)) => assign(world, action, device, &value),
            None => format!("{}: unchanged (cancelled)", action.def().label),
        };
        info!("{note}");
        world.resource_mut::<BindCapture>().1 = Some(note);
    }
    true
}

/// Binds the captured `value` to `action` with the swap rule of
/// [`Bindings::assign`], saves only what differs from the defaults and
/// returns the page's note.
pub fn assign(world: &mut World, action: Action, device: Device, value: &str) -> String {
    let desktop = desktop(world);
    let b = Bindings::from_settings(&world.resource::<UserSettings>().settings);
    let r = b.assign(action, device, value, desktop);
    if r.changes.is_empty() {
        return r.note;
    }
    let mut us = world.resource_mut::<UserSettings>();
    for (key, v) in &r.changes {
        let done = match v {
            Some(v) => us.settings.set(key, v).map(|_| ()),
            None => us.settings.unset(key),
        };
        if let Err(e) = done {
            warn!("{e}");
        }
    }
    if let Err(e) = us.save() {
        debug!("bindings not saved: {e}");
    }
    if let Some(mut c) = world.get_resource_mut::<BindCapture>() {
        c.1 = Some(r.note.clone());
    }
    r.note
}

/// Every key and button back to its default: out of the file.
pub fn reset(world: &mut World) -> Result<(), String> {
    let mut us = world.resource_mut::<UserSettings>();
    for key in Bindings::setting_keys() {
        us.settings.unset(&key)?;
    }
    if let Err(e) = us.save() {
        debug!("bindings not saved: {e}");
    }
    if let Some(mut c) = world.get_resource_mut::<BindCapture>() {
        c.1 = Some("All keys and buttons are back to their defaults".into());
    }
    Ok(())
}

/// The status line of a binding page: the capture's prompt, else the
/// conflicts.
pub fn status(world: &World, group: Option<usize>) -> String {
    let capture = world.get_resource::<BindCapture>();
    if let Some(a) = capture.and_then(|c| c.0) {
        return capture_prompt(a);
    }
    let note = capture.and_then(|c| c.1.clone());
    let Some(b) = world.get_resource::<ActiveBindings>() else {
        return String::new();
    };
    let c: Vec<String> = b
        .conflicts(desktop(world))
        .into_iter()
        .filter(|c| group.is_none_or(|g| c.action.def().group.index() == g))
        .filter(|c| c.with.is_none_or(|w| c.action < w))
        .map(|c| c.describe())
        .collect();
    let conflicts = match c.len() {
        0 => String::new(),
        _ => format!("Conflict: {}", c.join("; ")),
    };
    match note {
        Some(n) if conflicts.is_empty() => n,
        Some(n) => format!("{n}. {conflicts}"),
        None => conflicts,
    }
}

/// The capture's prompt (spec 3.2.5).
pub fn capture_prompt(a: Action) -> String {
    format!(
        "Press a key or gamepad button for {}... Esc / Start cancels",
        a.def().label
    )
}

/// The actions of a binding group's rows on this platform.
pub fn group_actions(world: &World, g: usize) -> Vec<Action> {
    let d = desktop(world);
    let Some(group) = ocw_client::bindings::Group::ALL.get(g) else {
        return Vec::new();
    };
    ACTIONS
        .iter()
        .filter(|a| a.group == *group && (d || !a.desktop_only))
        .map(|a| a.action)
        .collect()
}

/// Whether `a` has a conflict (on this platform).
pub fn in_conflict(world: &World, a: Action) -> bool {
    world
        .get_resource::<ActiveBindings>()
        .is_some_and(|b| b.conflicts(desktop(world)).iter().any(|c| c.action == a))
}

fn list(world: &World) -> String {
    let Some(b) = world.get_resource::<ActiveBindings>() else {
        return String::new();
    };
    let d = desktop(world);
    let mut out: Vec<String> = ACTIONS
        .iter()
        .filter(|a| d || !a.desktop_only)
        .map(|a| {
            format!(
                "{:<12} {:<22} key {:<10} pad {}",
                a.id,
                a.label,
                key_label(b.key(a.action)),
                pad_label(b.pad(a.action))
            )
        })
        .collect();
    let s = status(world, None);
    if !s.is_empty() {
        out.push(s);
    }
    out.join("\n")
}

fn register_commands(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("bind")
            .about("Show the key and button bindings, or bind ACTION to a KEY (--pad: a gamepad BUTTON); --reset: all defaults; --capture ACTION: the next key or button")
            .arg(Arg::new("action"))
            .arg(Arg::new("input"))
            .arg(
                Arg::new("pad")
                    .long("pad")
                    .action(ArgAction::SetTrue)
                    .help("INPUT is a gamepad button (South, East, North, West, LB, RB, Select, L3, R3, DPadUp …)"),
            )
            .arg(
                Arg::new("reset")
                    .long("reset")
                    .action(ArgAction::SetTrue)
                    .help("Every key and button back to its default"),
            )
            .arg(
                Arg::new("capture")
                    .long("capture")
                    .action(ArgAction::SetTrue)
                    .help("Wait for the next key or button for ACTION (Esc / Start: cancel)"),
            ),
        |world, m| {
            if m.get_flag("reset") {
                reset(world)?;
                return Ok("all keys and buttons are back to their defaults".into());
            }
            let Some(id) = m.get_one::<String>("action") else {
                return Ok(list(world));
            };
            let action = Action::by_id(id).ok_or_else(|| {
                format!(
                    "unknown action {id:?} (one of {})",
                    ACTIONS.iter().map(|a| a.id).collect::<Vec<_>>().join(", ")
                )
            })?;
            if m.get_flag("capture") {
                *world.resource_mut::<BindCapture>() = BindCapture(Some(action), None);
                return Ok(capture_prompt(action));
            }
            let Some(input) = m.get_one::<String>("input") else {
                let b = world.resource::<ActiveBindings>();
                return Ok(format!(
                    "{}: key {}, pad {}",
                    action.def().label,
                    key_label(b.key(action)),
                    pad_label(b.pad(action))
                ));
            };
            let (key, value) = if m.get_flag("pad") {
                (
                    action.pad_setting(),
                    pad_name(input)
                        .ok_or_else(|| format!("unknown gamepad button {input:?}"))?
                        .to_string(),
                )
            } else {
                (
                    action.key_setting(),
                    parse_keys(input).map_err(|_| {
                        format!("{input:?} cannot be bound (Esc, ` and F12 are the menu's and the console's)")
                    })?,
                )
            };
            let dev = if m.get_flag("pad") { Device::Pad } else { Device::Key };
            // One key or button: as the capture (it moves from another
            // action, spec 3.2.5); two keys or none: as set.
            if value != "none" && !value.contains(',') {
                return Ok(assign(world, action, dev, &value));
            }
            set(world, &key, &value)?;
            let b = Bindings::from_settings(&world.resource::<UserSettings>().settings);
            let mut out = format!("{key} = {value}");
            if let Some(c) = b.conflict_of(action, dev, desktop(world)) {
                out.push_str(&format!(" (conflict: {})", c.describe()));
            }
            Ok(out)
        },
    ))
    // A key pressed and released as the keyboard would (scripted runs and
    // scenes, `--at "5=key.tap P"`): the ride's bindings see it the next
    // frame, so a scene can show what a key does (the photo key's preview).
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("key.tap")
            .about("Press and release KEY for one frame, as the keyboard would (scripted runs and scenes): a key name of the input mapping without Shift, e.g. P, F5, Delete")
            .arg(Arg::new("key").required(true)),
        |world, m| {
            let name = m.get_one::<String>("key").cloned().unwrap_or_default();
            let code = ocw_client::bindings::key_name(&name)
                .filter(|k| !k.starts_with("Shift+"))
                .and_then(key_code)
                .ok_or_else(|| format!("{name:?} is not a key name (bind lists them; no Shift+)"))?;
            tap_key(world, code);
            Ok(format!("key {name} tapped"))
        },
    ))
    // A key held down until released (scripted runs and scenes: the soft
    // lock at 0 W of spec 3.2 needs ↓ held, `--at "3=key.hold Down on"`).
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("key.hold")
            .about("Hold KEY down (on) or let it go (off), as the keyboard would (scripted runs and scenes): a key name of the input mapping without Shift, e.g. Down")
            .arg(Arg::new("key").required(true))
            .arg(Arg::new("state").required(true).value_parser(["on", "off"])),
        |world, m| {
            let name = m.get_one::<String>("key").cloned().unwrap_or_default();
            let on = m.get_one::<String>("state").is_some_and(|s| s == "on");
            let code = ocw_client::bindings::key_name(&name)
                .filter(|k| !k.starts_with("Shift+"))
                .and_then(key_code)
                .ok_or_else(|| format!("{name:?} is not a key name (bind lists them; no Shift+)"))?;
            hold_key(world, code, on);
            Ok(format!("key {name} {}", if on { "held" } else { "released" }))
        },
    ));
}

/// Writes a press (`down`) or a release of `code`: the input systems keep
/// it held until the release.
pub fn hold_key(world: &mut World, code: KeyCode, down: bool) {
    use bevy::input::ButtonState;
    use bevy::input::keyboard::{Key, KeyboardInput, NativeKey};
    world.write_message(KeyboardInput {
        key_code: code,
        logical_key: Key::Unidentified(NativeKey::Unidentified),
        state: if down {
            ButtonState::Pressed
        } else {
            ButtonState::Released
        },
        text: None,
        repeat: false,
        window: Entity::PLACEHOLDER,
    });
}

/// Writes a press and a release of `code` (one frame's tap: the input
/// systems mark it just pressed and up again).
pub fn tap_key(world: &mut World, code: KeyCode) {
    use bevy::input::ButtonState;
    use bevy::input::keyboard::{Key, KeyboardInput, NativeKey};
    for state in [ButtonState::Pressed, ButtonState::Released] {
        world.write_message(KeyboardInput {
            key_code: code,
            logical_key: Key::Unidentified(NativeKey::Unidentified),
            state,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_render::console::{ConsoleCorePlugin, ConsoleState};

    #[test]
    fn every_key_and_button_choice_has_a_bevy_input() {
        for k in KEY_CHOICES.iter().filter(|k| **k != "none") {
            assert!(key_code(k).is_some(), "{k}");
        }
        for p in ocw_client::bindings::PAD_CHOICES.iter().filter(|p| {
            ![
                "none",
                ocw_client::bindings::HOLD_SELECT,
                ocw_client::bindings::TAP_LB,
            ]
            .contains(*p)
        }) {
            assert!(pad_button(p).is_some(), "{p}");
        }
        // Select held 1 s is read by `voice_toggles` (spec 3.2.6 Q3).
        assert_eq!(pad_button(ocw_client::bindings::HOLD_SELECT), None);
        assert_eq!(key_name_of(KeyCode::Escape), None);
        assert_eq!(key_name_of(KeyCode::Backquote), None);
        assert_eq!(pad_name_of(GamepadButton::Start), None);
        assert_eq!(key_code("Shift+M"), Some(KeyCode::KeyM));
    }

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .init_resource::<ButtonInput<KeyCode>>()
            .add_plugins((crate::settings::SettingsPlugin, BindingsPlugin));
        app.update();
        app
    }

    fn run(app: &mut App, line: &str) -> String {
        let n = app.world().resource::<ConsoleState>().log().len();
        app.world_mut().resource_mut::<ConsoleState>().queue(line);
        app.update();
        app.world().resource::<ConsoleState>().log()[n..].join("\n")
    }

    #[test]
    fn bindings_follow_the_settings_and_fire_on_their_keys() {
        let mut app = app();
        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(KeyCode::KeyA);
        let b = app.world().resource::<ActiveBindings>().clone();
        assert!(b.key_just_pressed(Action::Autodrive, &keys));
        let out = run(&mut app, "bind autodrive Y");
        assert!(out.ends_with("Autodrive: Y"), "{out}");
        app.update();
        let b = app.world().resource::<ActiveBindings>().clone();
        assert!(!b.key_just_pressed(Action::Autodrive, &keys));
        keys.press(KeyCode::KeyY);
        assert!(b.key_just_pressed(Action::Autodrive, &keys));
        // A key another action has moves (spec 3.2.5): the video gets C;
        // the camera key follows its binding.
        let out = run(&mut app, "bind camera V");
        assert!(
            out.ends_with("Camera reset: V (V was taken: Video recording now has C)"),
            "{out}"
        );
        app.update();
        let b = app.world().resource::<ActiveBindings>().clone();
        assert_eq!(b.key(Action::Camera), "V");
        assert_eq!(b.key(Action::Video), "C");
        assert_eq!(b.conflicts(true), []);
        // set makes a double binding: marked and listed.
        run(&mut app, "set keys.video V");
        app.update();
        assert!(run(&mut app, "bind").contains("Conflict: V: Camera reset and Video recording"));
        assert!(run(&mut app, "bind camera Escape").contains("cannot be bound"));
        // Two keys.
        assert!(run(&mut app, "bind u_turn U,F6").contains("keys.u_turn = U,F6"));
        run(&mut app, "bind --reset");
        app.update();
        assert!(app.world().resource::<ActiveBindings>().is_default());
        // Nothing of the mapping is left in the settings.
        let s = app.world().resource::<crate::settings::UserSettings>();
        assert!(
            !s.settings.to_toml().contains("keys"),
            "{}",
            s.settings.to_toml()
        );
    }

    /// Spec 3.2.5: the HUD's key lines and the junction fan's hint follow
    /// the mapping; the defaults are the HUD's own.
    #[test]
    fn the_hud_key_lines_follow_the_mapping() {
        let h = Bindings::default().hud_lines();
        let d = ocw_render::hud::RideKeys::default();
        assert_eq!(
            (h.short, h.route, h.free, h.plain, h.junction, h.pad),
            (d.short, d.route, d.free, d.plain, d.junction, d.pad)
        );
        let mut app = app();
        run(&mut app, "bind exit_left F5");
        app.update();
        let k = app.world().resource::<ocw_render::hud::RideKeys>();
        assert!(k.free.contains("F5 PgDn/E: exit"), "{}", k.free);
        assert_eq!(k.junction, "F5  < exit >  PgDn/E");
    }

    /// Spec 3.2 Q6: a press of D-pad down steps the navigation map's zoom
    /// (auto → 1 → 2 …) through the setting, as Z does.
    #[test]
    fn d_pad_down_steps_the_map_zoom_setting() {
        let mut app = app();
        app.init_resource::<ocw_render::navi_map::MapZoom>();
        let mut pad = Gamepad::default();
        pad.digital_mut().press(GamepadButton::DPadDown);
        let e = app.world_mut().spawn(pad).id();
        app.update();
        app.world_mut()
            .get_mut::<Gamepad>(e)
            .unwrap()
            .digital_mut()
            .clear();
        app.update();
        app.update();
        let s = app.world().resource::<crate::settings::UserSettings>();
        assert_eq!(s.value("display.map_zoom").to_string(), "1");
    }

    /// The photo key (2026-11-29: "yes, use p"): P or RB in the ride runs
    /// `screenshot` – on the desktop a photo of the window (to a file,
    /// with the preview), in the browser through its sink (the chosen
    /// folder or a download, as Captures → Screenshot); not while the
    /// console or the menu has the keys.
    #[test]
    fn key_tap_presses_a_key_through_the_keyboard_input() {
        use ocw_render::photo_preview::PhotoShot;
        let mut game = App::new();
        game.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .add_plugins((crate::settings::SettingsPlugin, BindingsPlugin));
        game.update();
        // A Dev command (scripted runs on a local server).
        assert!(run(&mut game, "key.tap P").contains("needs Dev"));
        game.world_mut().resource_mut::<ConsoleState>().permission = Permission::Dev;
        assert!(run(&mut game, "key.tap Shift+P").contains("not a key name"));
        assert!(run(&mut game, "key.tap Escape").contains("not a key name"));
        let out = run(&mut game, "key.tap p");
        assert!(out.contains("key p tapped"), "{out}");
        for _ in 0..3 {
            game.update();
        }
        let mut q = game.world_mut().query::<&PhotoShot>();
        assert_eq!(q.iter(game.world()).count(), 1, "the photo key's shot");
        let keys = game.world().resource::<ButtonInput<KeyCode>>();
        assert!(!keys.pressed(KeyCode::KeyP), "released again");
        // key.hold keeps a key down until it is let go (the soft lock's
        // scenes, spec 3.2 *Soft lock at 0 W*).
        assert!(run(&mut game, "key.hold Down on").contains("key Down held"));
        for _ in 0..3 {
            game.update();
        }
        let keys = game.world().resource::<ButtonInput<KeyCode>>();
        assert!(keys.pressed(KeyCode::ArrowDown), "held");
        assert!(run(&mut game, "key.hold Down off").contains("released"));
        game.update();
        let keys = game.world().resource::<ButtonInput<KeyCode>>();
        assert!(!keys.pressed(KeyCode::ArrowDown), "let go");
    }

    #[test]
    fn the_photo_key_takes_a_screenshot_in_the_ride_only() {
        use ocw_render::menu::InputContext;
        use ocw_render::photo_preview::PhotoShot;
        let shots = |app: &mut App| {
            let mut q = app.world_mut().query::<&PhotoShot>();
            q.iter(app.world()).count()
        };
        let tap = |app: &mut App, k: KeyCode| {
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(k);
            app.update();
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .reset_all();
            app.update();
            app.update();
        };
        let log = |app: &App| app.world().resource::<ConsoleState>().log().join("\n");
        // The desktop: a photo of the window.
        let mut game = app();
        game.insert_resource(InputContext::Ride);
        tap(&mut game, KeyCode::KeyP);
        assert_eq!(shots(&mut game), 1);
        assert!(
            log(&game).contains("saving a screenshot of the window"),
            "{}",
            log(&game)
        );
        // The console or the menu open: P is theirs (typing), no photo.
        for context in [InputContext::Console, InputContext::Menu] {
            game.insert_resource(context);
            tap(&mut game, KeyCode::KeyP);
            assert_eq!(shots(&mut game), 1, "{context:?}");
        }
        // RB on a pad.
        game.insert_resource(InputContext::Ride);
        let mut pad = Gamepad::default();
        pad.digital_mut().press(GamepadButton::RightTrigger);
        let e = game.world_mut().spawn(pad).id();
        game.update();
        game.world_mut()
            .get_mut::<Gamepad>(e)
            .unwrap()
            .digital_mut()
            .clear();
        game.update();
        game.update();
        assert_eq!(shots(&mut game), 2);
        // Rebound to F5: P does nothing, F5 takes the photo.
        run(&mut game, "bind photo F5");
        game.update();
        tap(&mut game, KeyCode::KeyP);
        assert_eq!(shots(&mut game), 2);
        tap(&mut game, KeyCode::F5);
        assert_eq!(shots(&mut game), 3);
        // The browser: its sink (folder or download), as Captures →
        // Screenshot.
        let mut web = app();
        web.insert_resource(ocw_render::stamp::ShotSink(std::sync::Arc::new(
            |name: &str, _| format!("Downloaded {name}"),
        )));
        tap(&mut web, KeyCode::KeyP);
        assert_eq!(shots(&mut web), 1);
        assert!(
            log(&web).contains("screenshot: saving OCW-"),
            "{}",
            log(&web)
        );
        assert_eq!(PHOTO_LINE, "screenshot");
    }

    /// A tap on LB is the navi's next screen: held long, with the right
    /// stick moved (the camera's zoom) or with RB (both grips in VR: the
    /// recentring) it is not.
    #[test]
    fn a_short_lb_press_without_the_stick_is_a_tap() {
        let mut t = LbTap::default();
        assert!(!t.step(true, false, 0.02));
        assert!(!t.step(true, false, 0.1));
        assert!(t.step(false, false, 0.02), "let go: a tap");
        assert!(!t.step(false, false, 0.02), "once");
        t.step(true, false, 0.02);
        t.step(true, true, 0.1);
        assert!(!t.step(false, false, 0.02), "zoomed");
        t.step(true, false, 0.02);
        t.step(true, false, 0.5);
        assert!(!t.step(false, false, 0.02), "held");
    }

    /// N through the systems: five screens, hidden (saved), the first.
    #[test]
    fn n_steps_the_navis_screens_and_saves_hidden() {
        use ocw_render::navi_map::ShowMap;
        use ocw_render::navi_screens::{NaviScreen, NaviScreens};
        let mut app = app();
        app.insert_resource(ShowMap(true));
        let mut seen = Vec::new();
        for _ in 0..6 {
            {
                let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                keys.reset_all();
                keys.press(KeyCode::KeyN);
            }
            app.update();
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .reset_all();
            app.update();
            let w = app.world();
            let saved = w.resource::<crate::settings::UserSettings>();
            assert_eq!(
                saved.value("display.map").to_string(),
                if w.resource::<ShowMap>().0 {
                    "on"
                } else {
                    "off"
                }
            );
            seen.push(w.resource::<NaviScreens>().shown(w.resource::<ShowMap>().0));
        }
        use NaviScreen::*;
        assert_eq!(
            seen,
            [
                Some(Ride),
                Some(Climb),
                Some(Totals),
                Some(Status),
                None,
                Some(Map)
            ]
        );
    }

    /// An app's hook drops or maps the shared map keys (OCW Studio: N its
    /// own 2D map, Z nothing) – no `set display.map…` line is queued.
    #[test]
    fn an_app_hook_drops_or_maps_the_map_keys() {
        #[derive(Resource, Default)]
        struct Toggled(u32);
        let press = |app: &mut App, k: KeyCode| {
            {
                let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                keys.reset_all();
                keys.press(k);
            }
            app.update();
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .reset_all();
            app.update();
        };
        let lines = |app: &App| app.world().resource::<ConsoleState>().log().join("\n");
        // Without a hook: N and Z set the game's settings.
        let mut game = app();
        game.init_resource::<ocw_render::navi_map::MapZoom>();
        press(&mut game, KeyCode::KeyN);
        press(&mut game, KeyCode::KeyZ);
        let s = game.world().resource::<crate::settings::UserSettings>();
        assert_eq!(s.value("display.map_zoom").to_string(), "1");
        // With the hook: N runs the app's function, Z is dropped.
        let mut studio = app();
        studio
            .init_resource::<Toggled>()
            .init_resource::<ocw_render::navi_map::MapZoom>()
            .insert_resource(BindingHooks {
                action: |a| match a {
                    Action::Map => ActionUse::Run(|w| w.resource_mut::<Toggled>().0 += 1),
                    Action::MapZoom => ActionUse::Drop,
                    _ => ActionUse::Shared,
                },
            });
        let before = lines(&studio);
        press(&mut studio, KeyCode::KeyN);
        press(&mut studio, KeyCode::KeyZ);
        press(&mut studio, KeyCode::KeyN);
        assert_eq!(studio.world().resource::<Toggled>().0, 2);
        assert_eq!(lines(&studio), before, "nothing queued on the console");
        let s = studio.world().resource::<crate::settings::UserSettings>();
        assert_eq!(s.value("display.map_zoom").to_string(), "auto");
    }

    #[test]
    fn the_capture_takes_the_next_key_or_button() {
        let mut app = app();
        run(&mut app, "bind --capture wild");
        assert_eq!(app.world().resource::<BindCapture>().0, Some(Action::Wild));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyK);
        assert!(capture(app.world_mut()));
        assert_eq!(app.world().resource::<BindCapture>().0, None);
        app.update();
        assert_eq!(
            app.world().resource::<ActiveBindings>().key(Action::Wild),
            "K"
        );
        // Shift held: the Shift binding; Esc cancels.
        run(&mut app, "bind --capture camera");
        {
            let mut k = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            k.reset_all();
            k.press(KeyCode::ShiftLeft);
            k.press(KeyCode::KeyN);
        }
        capture(app.world_mut());
        app.update();
        assert_eq!(
            app.world().resource::<ActiveBindings>().key(Action::Camera),
            "Shift+N"
        );
        run(&mut app, "bind --capture camera");
        {
            let mut k = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            k.reset_all();
            k.press(KeyCode::Escape);
        }
        assert!(capture(app.world_mut()));
        assert_eq!(app.world().resource::<BindCapture>().0, None);
        app.update();
        assert_eq!(
            app.world().resource::<ActiveBindings>().key(Action::Camera),
            "Shift+N"
        );
        assert!(!capture(app.world_mut()), "nothing waits");
    }

    /// Spec 3.2.5: the capture's prompt, a captured key that another
    /// action has (it moves, the other action gets the old key: no
    /// conflict), a captured pad button, the status line saying so.
    #[test]
    fn a_captured_key_of_another_action_swaps_and_the_page_says_so() {
        let mut app = app();
        run(&mut app, "bind --capture exit_left");
        assert_eq!(
            status(app.world(), None),
            "Press a key or gamepad button for Junction: exit left... Esc / Start cancels"
        );
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyU);
        assert!(capture(app.world_mut()));
        app.update();
        let b = app.world().resource::<ActiveBindings>().clone();
        assert_eq!(b.key(Action::ExitLeft), "U");
        assert_eq!(b.key(Action::UTurn), "Delete,Q", "the swap");
        assert_eq!(b.conflicts(true), []);
        assert_eq!(
            status(app.world(), None),
            "Junction: exit left: U (U was taken: U-turn now has Delete / Q)"
        );
        // Saved: only the two changed keys.
        let toml = app
            .world()
            .resource::<crate::settings::UserSettings>()
            .settings
            .to_toml();
        assert!(toml.contains("exit_left = \"U\""), "{toml}");
        assert!(toml.contains("u_turn = \"Delete,Q\""), "{toml}");
        assert!(!toml.contains("autodrive"), "{toml}");
        // A pad button.
        run(&mut app, "bind --capture u_turn");
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset_all();
        let mut pad = Gamepad::default();
        pad.digital_mut().press(GamepadButton::LeftTrigger);
        app.world_mut().spawn(pad);
        assert!(capture(app.world_mut()));
        app.update();
        assert_eq!(
            app.world().resource::<ActiveBindings>().pad(Action::UTurn),
            "LB"
        );
    }

    /// The camera reset (spec 3.2.5): C, a bound pad button the same –
    /// only in the ride, not in unicorn flight.
    #[test]
    fn the_camera_resets_by_its_key_and_its_pad_button() {
        use ocw_render::camera::CameraOrbit;
        use ocw_render::menu::InputContext;
        let turned = CameraOrbit {
            yaw: 2.0,
            pitch: 1.0,
            distance: 30.0,
        };
        let mut app = app();
        app.insert_resource(turned)
            .insert_resource(InputContext::Ride)
            .insert_resource(ocw_render::RideView::new(ocw_world::Route::test_loop()))
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(20),
            ))
            .init_resource::<ocw_render::camera::OrbitControl>()
            .add_systems(PostUpdate, ocw_render::camera::orbit_step);
        let orbit = |app: &mut App| {
            // Eased home over 0.4 s (spec 3.2.6).
            for _ in 0..25 {
                app.update();
            }
            *app.world().resource::<CameraOrbit>()
        };
        let home = |o: CameraOrbit| {
            let d = CameraOrbit::default();
            ocw_client::camera_stick::short_way(o.yaw, d.yaw).abs() < 1e-3
                && (o.pitch - d.pitch).abs() < 1e-3
                && (o.distance - d.distance).abs() < 1e-2
        };
        // C.
        crate::input_effect::tap_key(&mut app, Action::Camera);
        assert!(home(orbit(&mut app)));
        // R3, its default pad button (spec 3.2.6 Q3).
        app.insert_resource(turned);
        app.update();
        crate::input_effect::tap_button(&mut app, GamepadButton::RightThumb);
        assert!(home(orbit(&mut app)), "R3");
        // A pad button bound to it (as Settings → Controls → Input
        // mapping does).
        run(&mut app, "bind --pad camera LB");
        app.update();
        app.insert_resource(turned);
        crate::input_effect::tap_button(&mut app, GamepadButton::LeftTrigger);
        assert!(home(orbit(&mut app)), "the pad's camera");
        // Not with the menu open.
        app.insert_resource(turned)
            .insert_resource(InputContext::Menu);
        crate::input_effect::tap_button(&mut app, GamepadButton::LeftTrigger);
        crate::input_effect::tap_key(&mut app, Action::Camera);
        assert_eq!(orbit(&mut app), turned, "the menu has the keys");
        // Not in unicorn flight (the binding is first person there).
        app.insert_resource(InputContext::Ride);
        app.world_mut()
            .resource_mut::<ocw_render::RideView>()
            .flight = Some(Default::default());
        crate::input_effect::tap_button(&mut app, GamepadButton::LeftTrigger);
        assert_eq!(orbit(&mut app), turned, "flying");
    }

    /// The shared reader: key or pad, either counts; the pads alone
    /// without a keyboard.
    #[test]
    fn an_action_fires_by_its_key_or_its_pad_button() {
        let b = ActiveBindings::default();
        let photo = |k: &ButtonInput<KeyCode>, p: &Gamepad| {
            action_just_pressed(Some(&b), Action::Photo, Some(k), [p])
        };
        let mut keys = ButtonInput::<KeyCode>::default();
        let mut pad = Gamepad::default();
        assert!(!photo(&keys, &pad));
        keys.press(KeyCode::KeyP);
        assert!(photo(&keys, &pad));
        keys.clear();
        pad.digital_mut().press(GamepadButton::RightTrigger);
        assert!(action_just_pressed(None, Action::Photo, None, [&pad]));
        assert!(photo(&keys, &pad));
    }

    /// Spec 11.4.3 T2 *Structural safeguards*: no system reads a bindable
    /// action by its key alone. The camera reset, unicorn mode, video,
    /// fullscreen and restart once did (a pad button bound to them did
    /// nothing, found by the input → effect rows); every action system
    /// reads through [`ActionInput`] / [`action_just_pressed`], which take
    /// the key and the pad button alike. Scans the apps' and crates'
    /// sources: a function that reads an action's key alone
    /// (`key_just_pressed`, `key_pressed`, `key_fires`, or the key of a
    /// binding turned into a `KeyCode`) fails unless listed below with
    /// why its pad side is read next to it – and then every
    /// `key(Action::X)` there needs its `pad(Action::X)`.
    #[test]
    fn no_action_system_reads_only_the_key() {
        // (file, function, why the key is read on its own there).
        const PAIRED: &[(&str, &str, &str)] = &[
            (
                "crates/ocw-ui/src/controls.rs",
                "throttle_keys",
                "each key with the pads' throttle (`RidePads::read_bound`)",
            ),
            (
                "crates/ocw-ui/src/controls.rs",
                "free_ride_keys",
                "the pad side is held back by Select / the results panel",
            ),
            (
                "apps/desktop/src/input.rs",
                "steer",
                "the pad side is held back by Select / the results panel",
            ),
            (
                "crates/ocw-ui/src/input_effect.rs",
                "binding_keys",
                "the test rows press the key itself",
            ),
        ];
        // The readers themselves and the pure bindings model.
        const READERS: &[&str] = &[
            "crates/ocw-ui/src/bindings.rs",
            "crates/ocw-client/src/bindings.rs",
        ];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = Vec::new();
        for top in ["apps", "crates", "services"] {
            let Ok(dirs) = std::fs::read_dir(root.join(top)) else {
                continue;
            };
            for d in dirs.flatten() {
                rs_files(&d.path().join("src"), &mut files);
            }
        }
        assert!(files.len() > 50, "the sources: {}", files.len());
        let mut fails = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for f in &files {
            let rel = f
                .strip_prefix(&root)
                .unwrap_or(f)
                .to_string_lossy()
                .replace('\\', "/");
            if READERS.contains(&rel.as_str()) {
                continue;
            }
            let text = std::fs::read_to_string(f).unwrap_or_default();
            // Without the unit tests.
            let code = text.split("#[cfg(test)]\nmod tests").next().unwrap_or("");
            for (name, body) in functions(code) {
                // (egui's `key_pressed(egui::Key::…)` is text input.)
                let key_only = ["key_just_pressed(", "key_pressed(", "key_fires("]
                    .iter()
                    .any(|p| {
                        body.match_indices(p)
                            .any(|(i, _)| !body[i + p.len()..].starts_with("egui::"))
                    })
                    || (body.contains("first_key(") && body.contains("key_code("));
                if !key_only {
                    continue;
                }
                let Some((_, _, why)) = PAIRED.iter().find(|(p, n, _)| *p == rel && *n == name)
                else {
                    fails.push(format!(
                        "{rel}: fn {name} reads an action's key alone – read it with \
                         ocw_ui::bindings::ActionInput (key and pad button)"
                    ));
                    continue;
                };
                seen.insert((rel.clone(), name.clone()));
                // Closures `key(Action::X)` and `pad(Action::X)`.
                for (i, _) in body.match_indices("key(Action::") {
                    let rest = &body[i + "key(".len()..];
                    let action = &rest[..rest.find(')').unwrap_or(rest.len())];
                    if !body.contains(&format!("pad({action})")) {
                        fails.push(format!("{rel}: fn {name} ({why}): {action} alone"));
                    }
                }
            }
        }
        for (p, n, _) in PAIRED {
            assert!(
                seen.contains(&(p.to_string(), n.to_string())),
                "{p}: fn {n} is listed but reads no key alone any more"
            );
        }
        assert!(fails.is_empty(), "{}", fails.join("\n"));
    }

    fn rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                rs_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// The functions of a source file (name, body without comments), by
    /// their `fn` lines.
    fn functions(code: &str) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for line in code.lines() {
            let code_part = line.split("//").next().unwrap_or("");
            let t = code_part.trim_start();
            let t = t
                .strip_prefix("pub(crate) ")
                .or_else(|| t.strip_prefix("pub "))
                .unwrap_or(t);
            if let Some(rest) = t.strip_prefix("fn ") {
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                out.push((name, String::new()));
            }
            if let Some((_, body)) = out.last_mut() {
                body.push_str(code_part);
                body.push('\n');
            }
        }
        out
    }
}
