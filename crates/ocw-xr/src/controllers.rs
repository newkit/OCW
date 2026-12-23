//! The VR controllers (spec §14 Phase 11, 11B *Input in VR*, X1 v4.68):
//! the Oculus Touch controllers of the Quest 1 as **one more gamepad**.
//!
//! In VR the hands are on the bars and riding stays on the trainer, the
//! keys and the gamepad (Q4, Q7); the world-space menus with a controller
//! ray come with X3. Until then the Touch controllers drive what a gamepad
//! drives, mapped for VR (**decided 2026-11-17, Q10**: "VR mode: use the
//! controls. create a sensible mapping. make one analog stick for
//! front/back/left/right"): **the right stick rides** (the gamepad's left
//! stick: forward = faster, back = stop, left / right = steer and the
//! junction exits), **the left stick moves through the menu** while it is
//! open (D-pad flicks, its click confirms) and is free otherwise (the
//! gamepad's right stick: the unicorn's look):
//!
//! | Touch | Gamepad (Bevy) | Riding (default bindings) | Menu open |
//! |---|---|---|---|
//! | ☰ menu (left) | Start | open the menu | close |
//! | **right stick** | **left stick** | **forward faster, back stop, left / right steer and exits** | – (stage 2: rests) |
//! | **left stick** | right stick (menu closed) / D-pad flicks (menu open) | (unicorn mode: look) | **move** |
//! | left stick click | L3 / South (menu open) | Strava recording | **confirm** |
//! | right stick click | R3 | mute the voices | – |
//! | A | South | autodrive | confirm |
//! | B | East | U-turn | back |
//! | X | West | wild mode | – |
//! | Y | North | back to the route | – |
//! | left / right trigger | LT2 / RT2 (analog) | stop / faster (as before; *proposal*: free them for the Strava recording and the camera) | the laser pointer's click (stage 2) |
//! | left / right grip | LB / RB | **left, a short press: the bike computer's next screen** (the navi's pad button, spec 3.2 *VR (H4)*); right: a photo | previous / next tab |
//! | **both grips held 0.6 s** | – | **recentre the view** (the left grip with the right one is never the next screen) | – |
//!
//!
//! **Sticks everywhere** (spec 14I, decided 2026-12-20, v-next): every VR
//! page works with the sticks and buttons alone ([`PadMode`]). In the menu
//! the left stick moves the focus and changes a value (left / right), its
//! click or A confirms, B goes back, the grips switch tabs. **On a page
//! with the globe** (Change world, Regions, Download for offline) the
//! right stick turns the globe (x spins, y tilts), the right trigger zooms
//! in and the left one out (analog, the desktop pad's rate), A picks at
//! the crosshair ([`globe_sticks`]) – none of it reaches the gamepad, so
//! the ride's steering rests while the page is open (the ride goes on, the
//! exits follow the road) –, while the left stick, its click and B still
//! work the list beside it. **In the workshop** the sticks are as on a
//! gamepad: the left stick chooses, the right stick turns the view.
//!
//! **The laser pointer** (stage 2, [`crate::pointer`]): while the menu is
//! open a ray from the pointing hand's aim pose ([`ControllerState::aim`])
//! meets the menu's panel; its trigger clicks, drags a value and grabs the
//! globe. So in the menu the right stick and the triggers reach the
//! gamepad no more (the right stick neither rides nor moves the focus);
//! on a globe page the pointing hand's trigger never zooms
//! ([`globe_sticks_pointing`]).
//!
//! The riding stick has a radial dead zone ([`STICK_DEAD_ZONE`]): a
//! resting thumb neither steers nor changes the power. Faster and stop work
//! like the keyboard's ↑ / ↓ (the game's pad rule: beyond half way; held
//! forward ramps the power like a held ↑); steering is proportional to the
//! stick's deflection, as with a gamepad.
//!
//! The binding tables ([`BINDINGS`]) are what the OpenXR layer suggests to
//! the runtime (`xrSuggestInteractionProfileBindings`) for the Touch
//! profile and the Khronos simple controller; [`PadMapper`] turns one
//! frame's [`ControllerState`] (after `xrSyncActions`) into gamepad values.
//! Pure: tested here without a headset.

use std::fmt::Write as _;

use crate::Pose;
use crate::pointer::Hand;
use crate::session::XrError;

/// Where the controllers come from: the OpenXR layer (`xrSyncActions` and
/// the action states, every frame) or the mock.
pub trait ControllerSource {
    /// This frame's state; `None` when the runtime has no controllers for
    /// us (no action set attached).
    fn sync_controllers(&mut self) -> Result<Option<ControllerState>, XrError>;
}

/// The Oculus Touch interaction profile (Quest 1 / 2 / Rift S over Link).
pub const TOUCH_PROFILE: &str = "/interaction_profiles/oculus/touch_controller";
/// The Khronos simple controller: every runtime knows it (a fallback).
pub const SIMPLE_PROFILE: &str = "/interaction_profiles/khr/simple_controller";

/// The action set's name (OpenXR names: lower-case, digits, `-_.`).
pub const ACTION_SET: &str = "ride";
pub const ACTION_SET_LOCALIZED: &str = "Riding";

/// What an input reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    /// A button (`…/click`): `XrAction` of type boolean.
    Button,
    /// A trigger or grip (`…/value`): float, 0 … 1.
    Value,
    /// A thumbstick: a 2D vector, −1 … 1 each.
    Stick,
}

/// One input of the controllers (one OpenXR action each).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Input {
    Menu,
    A,
    B,
    X,
    Y,
    LeftTrigger,
    RightTrigger,
    LeftGrip,
    RightGrip,
    LeftStick,
    RightStick,
    LeftStickClick,
    RightStickClick,
}

impl Input {
    pub const ALL: [Input; 13] = [
        Input::Menu,
        Input::A,
        Input::B,
        Input::X,
        Input::Y,
        Input::LeftTrigger,
        Input::RightTrigger,
        Input::LeftGrip,
        Input::RightGrip,
        Input::LeftStick,
        Input::RightStick,
        Input::LeftStickClick,
        Input::RightStickClick,
    ];
    pub const COUNT: usize = Self::ALL.len();

    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|i| *i == self)
            .expect("every input is listed")
    }

    /// The action's name (OpenXR rules).
    pub fn name(self) -> &'static str {
        match self {
            Input::Menu => "menu",
            Input::A => "button_a",
            Input::B => "button_b",
            Input::X => "button_x",
            Input::Y => "button_y",
            Input::LeftTrigger => "trigger_left",
            Input::RightTrigger => "trigger_right",
            Input::LeftGrip => "grip_left",
            Input::RightGrip => "grip_right",
            Input::LeftStick => "stick_left",
            Input::RightStick => "stick_right",
            Input::LeftStickClick => "stick_left_click",
            Input::RightStickClick => "stick_right_click",
        }
    }

    /// The name the runtime shows in its binding editor.
    pub fn localized(self) -> &'static str {
        match self {
            Input::Menu => "Menu",
            Input::A => "A (confirm, autodrive)",
            Input::B => "B (back, U-turn)",
            Input::X => "X (wild mode)",
            Input::Y => "Y (back to the route)",
            Input::LeftTrigger => "Left trigger (stop)",
            Input::RightTrigger => "Right trigger (faster)",
            Input::LeftGrip => "Left grip",
            Input::RightGrip => "Right grip",
            Input::LeftStick => "Left stick (menu)",
            Input::RightStick => "Right stick (ride: faster, stop, steer, exits)",
            Input::LeftStickClick => "Left stick click",
            Input::RightStickClick => "Right stick click",
        }
    }

    pub fn kind(self) -> InputKind {
        match self {
            Input::LeftTrigger | Input::RightTrigger | Input::LeftGrip | Input::RightGrip => {
                InputKind::Value
            }
            Input::LeftStick | Input::RightStick => InputKind::Stick,
            _ => InputKind::Button,
        }
    }
}

/// A suggested binding: `input` on `path` of `profile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub profile: &'static str,
    pub input: Input,
    pub path: &'static str,
}

const fn touch(input: Input, path: &'static str) -> Binding {
    Binding {
        profile: TOUCH_PROFILE,
        input,
        path,
    }
}

const fn simple(input: Input, path: &'static str) -> Binding {
    Binding {
        profile: SIMPLE_PROFILE,
        input,
        path,
    }
}

/// Every suggested binding (OpenXR 1.0 §6.4: the Touch profile's
/// component paths; the simple controller has only select and menu).
pub const BINDINGS: &[Binding] = &[
    touch(Input::Menu, "/user/hand/left/input/menu/click"),
    touch(Input::A, "/user/hand/right/input/a/click"),
    touch(Input::B, "/user/hand/right/input/b/click"),
    touch(Input::X, "/user/hand/left/input/x/click"),
    touch(Input::Y, "/user/hand/left/input/y/click"),
    touch(Input::LeftTrigger, "/user/hand/left/input/trigger/value"),
    touch(Input::RightTrigger, "/user/hand/right/input/trigger/value"),
    touch(Input::LeftGrip, "/user/hand/left/input/squeeze/value"),
    touch(Input::RightGrip, "/user/hand/right/input/squeeze/value"),
    touch(Input::LeftStick, "/user/hand/left/input/thumbstick"),
    touch(Input::RightStick, "/user/hand/right/input/thumbstick"),
    touch(
        Input::LeftStickClick,
        "/user/hand/left/input/thumbstick/click",
    ),
    touch(
        Input::RightStickClick,
        "/user/hand/right/input/thumbstick/click",
    ),
    simple(Input::Menu, "/user/hand/left/input/menu/click"),
    simple(Input::A, "/user/hand/right/input/select/click"),
    simple(Input::B, "/user/hand/right/input/menu/click"),
];

/// The aim poses' actions (left, right) for the laser pointer (14I stage
/// 2): name and the name the runtime shows.
pub const AIM_ACTIONS: [(&str, &str); 2] = [
    ("aim_left", "Left hand pointer"),
    ("aim_right", "Right hand pointer (menu)"),
];
/// Their paths – the same in the Touch profile and the simple controller
/// (OpenXR 1.0, 6.4: every hand of both has `aim/pose`).
pub const AIM_PATHS: [&str; 2] = [
    "/user/hand/left/input/aim/pose",
    "/user/hand/right/input/aim/pose",
];

/// The profiles [`BINDINGS`] suggests, in order.
pub fn profiles() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for b in BINDINGS {
        if !out.contains(&b.profile) {
            out.push(b.profile);
        }
    }
    out
}

/// The bindings of one profile.
pub fn bindings_of(profile: &str) -> impl Iterator<Item = &'static Binding> + '_ {
    BINDINGS.iter().filter(move |b| b.profile == profile)
}

/// One input's value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InputValue {
    Button(bool),
    Value(f32),
    Stick([f32; 2]),
}

impl InputValue {
    fn rest(kind: InputKind) -> Self {
        match kind {
            InputKind::Button => Self::Button(false),
            InputKind::Value => Self::Value(0.0),
            InputKind::Stick => Self::Stick([0.0; 2]),
        }
    }
}

/// The controllers after one `xrSyncActions`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControllerState {
    values: [InputValue; Input::COUNT],
    /// Some action is bound and active (a controller is on and the session
    /// has the input focus).
    pub active: bool,
    /// Each hand's aim pose (left, right) in the tracking space – OpenXR's
    /// `…/input/aim/pose`, WebXR's `targetRaySpace` – for the laser
    /// pointer ([`crate::pointer`]); `None`: not tracked this frame.
    pub aim: [Option<Pose>; 2],
}

impl Default for ControllerState {
    fn default() -> Self {
        Self {
            values: Input::ALL.map(|i| InputValue::rest(i.kind())),
            active: false,
            aim: [None; 2],
        }
    }
}

impl ControllerState {
    /// Every input at rest; `active` as given.
    pub fn at_rest(active: bool) -> Self {
        Self {
            active,
            ..Default::default()
        }
    }

    pub fn get(&self, i: Input) -> InputValue {
        self.values[i.index()]
    }

    /// Sets an input (a value of another kind is ignored).
    pub fn set(&mut self, i: Input, v: InputValue) {
        let ok = matches!(
            (i.kind(), v),
            (InputKind::Button, InputValue::Button(_))
                | (InputKind::Value, InputValue::Value(_))
                | (InputKind::Stick, InputValue::Stick(_))
        );
        if ok {
            self.values[i.index()] = v;
        }
    }

    pub fn button(&self, i: Input) -> bool {
        matches!(self.get(i), InputValue::Button(true))
    }

    pub fn value(&self, i: Input) -> f32 {
        match self.get(i) {
            InputValue::Value(v) => v,
            InputValue::Button(b) => f32::from(u8::from(b)),
            InputValue::Stick(s) => s[0].hypot(s[1]),
        }
    }

    pub fn stick(&self, i: Input) -> [f32; 2] {
        match self.get(i) {
            InputValue::Stick(s) => s,
            _ => [0.0; 2],
        }
    }

    /// What changed since `before`, for the log (`VR controllers: A down,
    /// trigger_right 0.75, stick_left (0.0, 1.0)`); analog values in steps
    /// of 0.25, so a resting hand writes nothing. Empty when nothing did.
    pub fn changes(&self, before: &ControllerState) -> String {
        let step = |v: f32| (v * 4.0).round() / 4.0;
        let mut out = String::new();
        let mut add = |s: String| {
            if !out.is_empty() {
                out.push_str(", ");
            }
            out.push_str(&s);
        };
        if self.active != before.active {
            add(if self.active {
                "active".into()
            } else {
                "inactive".into()
            });
        }
        for i in Input::ALL {
            match (self.get(i), before.get(i)) {
                (InputValue::Button(a), InputValue::Button(b)) if a != b => {
                    add(format!("{} {}", i.name(), if a { "down" } else { "up" }))
                }
                (InputValue::Value(a), InputValue::Value(b)) if step(a) != step(b) => {
                    add(format!("{} {:.2}", i.name(), step(a)))
                }
                (InputValue::Stick(a), InputValue::Stick(b))
                    if step(a[0]) != step(b[0]) || step(a[1]) != step(b[1]) =>
                {
                    let mut s = String::new();
                    let _ = write!(s, "{} ({:.2}, {:.2})", i.name(), step(a[0]), step(a[1]));
                    add(s)
                }
                _ => {}
            }
        }
        out
    }
}

/// A gamepad button (Bevy's `GamepadButton` names; the renderer maps them).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PadButton {
    South,
    East,
    West,
    North,
    Start,
    LeftThumb,
    RightThumb,
    /// LB / RB (Bevy: `LeftTrigger` / `RightTrigger`).
    LeftBumper,
    RightBumper,
    /// LT2 / RT2, analog (Bevy: `LeftTrigger2` / `RightTrigger2`).
    LeftTrigger2,
    RightTrigger2,
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
}

/// A gamepad axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PadAxis {
    LeftStickX,
    LeftStickY,
    RightStickX,
    RightStickY,
}

/// The fixed map of controller buttons and analog inputs to gamepad
/// buttons (the sticks go to the axes and the D-pad, see [`PadMapper`]).
pub const PAD_BUTTONS: &[(Input, PadButton)] = &[
    (Input::Menu, PadButton::Start),
    (Input::A, PadButton::South),
    (Input::B, PadButton::East),
    (Input::X, PadButton::West),
    (Input::Y, PadButton::North),
    (Input::LeftStickClick, PadButton::LeftThumb),
    (Input::RightStickClick, PadButton::RightThumb),
    (Input::LeftGrip, PadButton::LeftBumper),
    (Input::RightGrip, PadButton::RightBumper),
    (Input::LeftTrigger, PadButton::LeftTrigger2),
    (Input::RightTrigger, PadButton::RightTrigger2),
];

/// The riding stick's radial dead zone: below it the stick rests, beyond
/// it the deflection is rescaled to 0 … 1 (no jump at the edge).
pub const STICK_DEAD_ZONE: f32 = 0.15;

/// `v` (a stick, −1 … 1 each) without the dead zone: 0 inside, rescaled
/// outside, the direction kept.
pub fn dead_zone(v: [f32; 2]) -> [f32; 2] {
    let len = v[0].hypot(v[1]);
    if len <= STICK_DEAD_ZONE {
        return [0.0; 2];
    }
    let k = ((len - STICK_DEAD_ZONE) / (1.0 - STICK_DEAD_ZONE)).min(1.0) / len;
    [v[0] * k, v[1] * k]
}

/// A stick is flicked (a D-pad press) beyond this …
pub const FLICK_ON: f32 = 0.7;
/// … and released below this (hysteresis: no chatter at the edge).
pub const FLICK_OFF: f32 = 0.4;
/// Both grips beyond this …
pub const GRIP_HELD: f32 = 0.8;
/// … for this long recentre the view (once per squeeze).
pub const RECENTRE_HOLD_S: f32 = 0.6;

/// One frame's gamepad: every button's value (0 … 1), every axis.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PadFrame {
    pub buttons: Vec<(PadButton, f32)>,
    pub axes: Vec<(PadAxis, f32)>,
    /// The recentre gesture completed this frame.
    pub recentre: bool,
}

impl PadFrame {
    pub fn button(&self, b: PadButton) -> f32 {
        self.buttons
            .iter()
            .find(|(x, _)| *x == b)
            .map_or(0.0, |(_, v)| *v)
    }

    pub fn axis(&self, a: PadAxis) -> f32 {
        self.axes
            .iter()
            .find(|(x, _)| *x == a)
            .map_or(0.0, |(_, v)| *v)
    }
}

/// What the controllers drive this frame (spec 14 Phase 14, 14I *Sticks
/// everywhere*, v-next): the renderer sets it every frame from the menu,
/// the globe and the workshop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PadMode {
    /// Riding: the right stick rides, the left stick is free (or the
    /// exits, [`PadMapper::exits_on_left_stick`]).
    #[default]
    Ride,
    /// The menu is open: the left stick moves (D-pad flicks), its click and
    /// A confirm, B goes back; the right stick and the triggers belong to
    /// the laser pointer's hand (stage 2, [`crate::pointer`]: the trigger
    /// clicks) and reach neither the ride nor the focus – the steering
    /// rests while the menu is open (the exits follow the road).
    Menu,
    /// A menu page with the globe beside it (Change world, Regions,
    /// Download for offline; decided 2026-12-20): as [`PadMode::Menu`] for
    /// the list (left stick, its click, B), but the right stick, the
    /// triggers and A belong to the globe ([`globe_sticks`]) – nothing of
    /// them reaches the gamepad, so the ride's steering rests (the exits
    /// follow the road) and the right stick does not move the list.
    Globe,
    /// A scene with its own pad controls (the workshop, the dressing room):
    /// the sticks as on a gamepad – the left stick chooses, the right stick
    /// turns the view.
    Scene,
}

/// Turns controller states into gamepad frames (Q10's map, see the module
/// docs): the right stick to the riding stick, the left stick's flicks as
/// D-pad presses (with hysteresis) while the menu is open, and the
/// recentre gesture.
#[derive(Debug, Clone, Default)]
pub struct PadMapper {
    /// D-pad up, down, left, right held by the stick.
    flick: [bool; 4],
    grips_s: f32,
    recentred: bool,
    /// What the controllers drive (the renderer sets it every frame).
    pub mode: PadMode,
    /// While the menu is closed, the left stick's sideways flicks are the
    /// D-pad's left / right – the junction exits (the keyboard's Delete /
    /// Page Down) – and only its Y stays the free stick (WebXR, spec §14
    /// Phase 14, 14I W2: the Quest's left menu button belongs to the
    /// system, so the left stick carries the exits and its click the menu).
    pub exits_on_left_stick: bool,
}

/// The globe's share of the controllers in [`PadMode::Globe`]: the right
/// stick turns (x spins, y tilts; dead zone as the riding stick's), the
/// right trigger zooms in and the left one out (analog: `zoom` −1 … 1),
/// A picks at the crosshair (`pick`: held now; the caller takes the
/// press).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GlobeSticks {
    pub turn: [f32; 2],
    pub zoom: f32,
    pub pick: bool,
}

/// The globe's input from one frame's controllers (rest when inactive).
pub fn globe_sticks(s: &ControllerState) -> GlobeSticks {
    if !s.active {
        return GlobeSticks::default();
    }
    GlobeSticks {
        turn: dead_zone(s.stick(Input::RightStick)),
        zoom: (s.value(Input::RightTrigger) - s.value(Input::LeftTrigger)).clamp(-1.0, 1.0),
        pick: s.button(Input::A),
    }
}

/// The globe's input with the laser pointer (stage 2): `pointing` is the
/// hand whose ray is on the menu's panel, `on_globe` whether its dot is on
/// the globe. That hand's trigger is the pointer's click and grab, never a
/// zoom; the other trigger zooms as in stage 1 (the right in, the left
/// out); with the dot on the globe the right stick's y zooms (up: in) and
/// only its x spins (the grab turns every way). Without a ray on the panel
/// (no aim pose: the sticks alone) it is [`globe_sticks`].
pub fn globe_sticks_pointing(
    s: &ControllerState,
    pointing: Option<Hand>,
    on_globe: bool,
) -> GlobeSticks {
    let mut g = globe_sticks(s);
    let Some(hand) = pointing.filter(|_| s.active) else {
        return g;
    };
    let rt = if hand == Hand::Right {
        0.0
    } else {
        s.value(Input::RightTrigger)
    };
    let lt = if hand == Hand::Left {
        0.0
    } else {
        s.value(Input::LeftTrigger)
    };
    g.zoom = rt - lt;
    if on_globe {
        g.zoom += g.turn[1];
        g.turn[1] = 0.0;
    }
    g.zoom = g.zoom.clamp(-1.0, 1.0);
    g
}

impl PadMapper {
    pub fn map(&mut self, s: &ControllerState, dt_s: f32) -> PadFrame {
        // Inactive (no focus, controllers off): everything at rest.
        let rest = ControllerState::default();
        let s = if s.active { s } else { &rest };
        let globe = self.mode == PadMode::Globe;
        let menu = matches!(self.mode, PadMode::Menu | PadMode::Globe);
        let scene = self.mode == PadMode::Scene;
        // On a globe page the triggers, A and Y are the globe's (Y would
        // hand the globe the pad as on the desktop: in VR it has the right
        // stick all the time); in the menu the triggers are the laser
        // pointer's click (stage 2).
        let globes = |i: Input| {
            (globe && matches!(i, Input::A | Input::Y))
                || (menu && matches!(i, Input::LeftTrigger | Input::RightTrigger))
        };
        let mut buttons: Vec<(PadButton, f32)> = PAD_BUTTONS
            .iter()
            // In the menu the left stick's click confirms (South, below).
            .filter(|(i, _)| !(menu && *i == Input::LeftStickClick))
            .map(|(i, b)| {
                let v = if globes(*i) { 0.0 } else { s.value(*i) };
                (*b, v.clamp(0.0, 1.0))
            })
            .collect();
        if menu {
            let a = if globe { 0.0 } else { s.value(Input::A) };
            let confirm = a.max(s.value(Input::LeftStickClick));
            if let Some(south) = buttons.iter_mut().find(|(b, _)| *b == PadButton::South) {
                south.1 = confirm.clamp(0.0, 1.0);
            }
            buttons.push((PadButton::LeftThumb, 0.0));
        }
        // The right stick rides (the gamepad's left stick); the left stick
        // moves through the menu, or is the free right stick.
        let [lx, ly] = s.stick(Input::LeftStick);
        // A scene: the sticks as on a gamepad (left chooses, right turns).
        // In the menu (with the globe or not) the right stick rides no
        // more and moves no focus (the gamepad's left stick would do both).
        let [rx, ry] = if menu {
            [0.0; 2]
        } else if scene {
            dead_zone([lx, ly])
        } else {
            dead_zone(s.stick(Input::RightStick))
        };
        let (fx, fy) = if menu { (lx, ly) } else { (0.0, 0.0) };
        let exits = self.mode == PadMode::Ride && self.exits_on_left_stick;
        let (free_x, free_y) = if menu {
            (0.0, 0.0)
        } else if scene {
            let [x, y] = dead_zone(s.stick(Input::RightStick));
            (x, y)
        } else {
            let [x, y] = dead_zone([lx, ly]);
            (if exits { 0.0 } else { x }, y)
        };
        let fx = if exits { lx } else { fx };
        let dirs = [fy, -fy, -fx, fx];
        for (held, v) in self.flick.iter_mut().zip(dirs) {
            *held = if *held { v > FLICK_OFF } else { v > FLICK_ON };
        }
        for (b, held) in [
            PadButton::DPadUp,
            PadButton::DPadDown,
            PadButton::DPadLeft,
            PadButton::DPadRight,
        ]
        .into_iter()
        .zip(self.flick)
        {
            buttons.push((b, f32::from(u8::from(held))));
        }
        let grips = s.value(Input::LeftGrip) > GRIP_HELD && s.value(Input::RightGrip) > GRIP_HELD;
        let mut recentre = false;
        if grips {
            self.grips_s += dt_s.max(0.0);
            if self.grips_s >= RECENTRE_HOLD_S && !self.recentred {
                self.recentred = true;
                recentre = true;
            }
        } else {
            self.grips_s = 0.0;
            self.recentred = false;
        }
        PadFrame {
            buttons,
            axes: vec![
                (PadAxis::LeftStickX, rx),
                (PadAxis::LeftStickY, ry),
                (PadAxis::RightStickX, free_x),
                (PadAxis::RightStickY, free_y),
            ],
            recentre,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The component paths of the Oculus Touch profile (OpenXR 1.0,
    /// §6.4 *Interaction Profile Paths*), per hand.
    const TOUCH_LEFT: &[&str] = &[
        "x/click",
        "x/touch",
        "y/click",
        "y/touch",
        "menu/click",
        "squeeze/value",
        "trigger/value",
        "trigger/touch",
        "thumbstick",
        "thumbstick/x",
        "thumbstick/y",
        "thumbstick/click",
        "thumbstick/touch",
        "thumbrest/touch",
    ];
    const TOUCH_RIGHT: &[&str] = &[
        "a/click",
        "a/touch",
        "b/click",
        "b/touch",
        "system/click",
        "squeeze/value",
        "trigger/value",
        "trigger/touch",
        "thumbstick",
        "thumbstick/x",
        "thumbstick/y",
        "thumbstick/click",
        "thumbstick/touch",
        "thumbrest/touch",
    ];
    const SIMPLE_EACH: &[&str] = &["select/click", "menu/click"];

    fn component(path: &str) -> (&str, &str) {
        let rest = path.strip_prefix("/user/hand/").expect("a hand path");
        let (hand, rest) = rest.split_once('/').expect("hand/…");
        (hand, rest.strip_prefix("input/").expect("an input"))
    }

    /// Every suggested path exists in its profile, with the kind the
    /// action has (OpenXR rejects the whole suggestion otherwise:
    /// `XR_ERROR_PATH_UNSUPPORTED`).
    #[test]
    fn every_binding_is_a_real_component_of_its_profile() {
        for b in BINDINGS {
            let (hand, comp) = component(b.path);
            let list = match (b.profile, hand) {
                (TOUCH_PROFILE, "left") => TOUCH_LEFT,
                (TOUCH_PROFILE, "right") => TOUCH_RIGHT,
                (SIMPLE_PROFILE, "left" | "right") => SIMPLE_EACH,
                other => panic!("unknown {other:?}"),
            };
            assert!(list.contains(&comp), "{} not in {}", b.path, b.profile);
            let ok = match b.input.kind() {
                InputKind::Button => comp.ends_with("/click"),
                InputKind::Value => comp.ends_with("/value"),
                InputKind::Stick => comp == "thumbstick",
            };
            assert!(ok, "{:?} on {}", b.input, b.path);
            // The system button is the runtime's (Meta's menu): never ours.
            assert_ne!(comp, "system/click");
        }
    }

    /// The Touch profile binds every input exactly once; each profile binds
    /// a path once.
    #[test]
    fn the_touch_profile_binds_every_input_once() {
        for i in Input::ALL {
            let n = bindings_of(TOUCH_PROFILE).filter(|b| b.input == i).count();
            assert_eq!(n, 1, "{i:?}");
        }
        for p in profiles() {
            let mut paths: Vec<&str> = bindings_of(p).map(|b| b.path).collect();
            let n = paths.len();
            paths.sort();
            paths.dedup();
            assert_eq!(paths.len(), n, "{p}: a path twice");
        }
        assert_eq!(profiles(), vec![TOUCH_PROFILE, SIMPLE_PROFILE]);
    }

    /// The aim poses: real components of both profiles, names after
    /// OpenXR's rules and not taken by an input.
    #[test]
    fn the_aim_poses_are_bound_on_both_hands() {
        for path in AIM_PATHS {
            let (hand, comp) = component(path);
            assert!(hand == "left" || hand == "right");
            assert_eq!(comp, "aim/pose");
        }
        assert!(AIM_PATHS[0].contains("/left/") && AIM_PATHS[1].contains("/right/"));
        for (name, localized) in AIM_ACTIONS {
            assert!(name.bytes().all(|c| c.is_ascii_lowercase() || c == b'_'));
            assert!(!localized.is_empty());
            assert!(Input::ALL.iter().all(|i| i.name() != name));
        }
    }

    /// OpenXR's naming rules for actions and action sets.
    #[test]
    fn action_names_follow_openxr_rules() {
        let ok = |s: &str| {
            !s.is_empty()
                && s.len() < 64
                && s.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"-_.".contains(&c))
        };
        assert!(ok(ACTION_SET));
        let mut names: Vec<&str> = Input::ALL.iter().map(|i| i.name()).collect();
        for n in &names {
            assert!(ok(n), "{n}");
        }
        names.sort();
        names.dedup();
        assert_eq!(names.len(), Input::COUNT, "names are unique");
        assert!(Input::ALL.iter().all(|i| !i.localized().is_empty()));
    }

    /// Every controller button goes to its own gamepad button.
    #[test]
    fn every_button_has_its_own_pad_button() {
        let mut pads: Vec<PadButton> = PAD_BUTTONS.iter().map(|(_, b)| *b).collect();
        pads.sort();
        pads.dedup();
        assert_eq!(pads.len(), PAD_BUTTONS.len());
        for i in Input::ALL {
            let mapped = PAD_BUTTONS.iter().any(|(x, _)| *x == i);
            assert_eq!(mapped, i.kind() != InputKind::Stick, "{i:?}");
        }
        assert!(PAD_BUTTONS.contains(&(Input::Menu, PadButton::Start)));
        assert!(PAD_BUTTONS.contains(&(Input::A, PadButton::South)));
        assert!(PAD_BUTTONS.contains(&(Input::B, PadButton::East)));
    }

    fn state(f: impl FnOnce(&mut ControllerState)) -> ControllerState {
        let mut s = ControllerState::at_rest(true);
        f(&mut s);
        s
    }

    #[test]
    fn buttons_and_triggers_become_pad_values() {
        let mut m = PadMapper::default();
        let s = state(|s| {
            s.set(Input::A, InputValue::Button(true));
            s.set(Input::RightTrigger, InputValue::Value(0.6));
            s.set(Input::RightStick, InputValue::Stick([0.6, -0.8]));
        });
        let f = m.map(&s, 0.014);
        assert_eq!(f.button(PadButton::South), 1.0);
        assert_eq!(f.button(PadButton::East), 0.0);
        assert!((f.button(PadButton::RightTrigger2) - 0.6).abs() < 1e-6);
        // Full deflection stays full past the dead zone.
        assert!((f.axis(PadAxis::LeftStickX) - 0.6).abs() < 1e-6);
        assert!((f.axis(PadAxis::LeftStickY) + 0.8).abs() < 1e-6);
        assert!(!f.recentre);
        // A value of the wrong kind is ignored.
        let mut s2 = s;
        s2.set(Input::A, InputValue::Value(0.5));
        assert_eq!(s2.get(Input::A), InputValue::Button(true));
    }

    /// Without focus (the runtime's menu over us) the pad rests.
    #[test]
    fn an_inactive_state_rests() {
        let mut m = PadMapper::default();
        let mut s = state(|s| s.set(Input::A, InputValue::Button(true)));
        s.active = false;
        let f = m.map(&s, 0.014);
        assert!(f.buttons.iter().all(|(_, v)| *v == 0.0));
        assert!(f.axes.iter().all(|(_, v)| *v == 0.0));
    }

    /// Q10 (2026-11-17): the right stick rides – forward faster, back
    /// stop, left / right steer – through the gamepad's left stick, with a
    /// dead zone and proportional beyond it; the left stick does not ride.
    #[test]
    fn the_right_stick_rides() {
        let mut m = PadMapper::default();
        let right = |x: f32, y: f32| state(|s| s.set(Input::RightStick, InputValue::Stick([x, y])));
        // A resting thumb: nothing.
        let f = m.map(&right(0.1, -0.08), 0.01);
        assert_eq!(
            (f.axis(PadAxis::LeftStickX), f.axis(PadAxis::LeftStickY)),
            (0.0, 0.0)
        );
        // Proportional steering beyond the dead zone.
        let half = m.map(&right(0.575, 0.0), 0.01).axis(PadAxis::LeftStickX);
        assert!((half - 0.5).abs() < 1e-5, "{half}");
        let full = m.map(&right(-1.0, 0.0), 0.01).axis(PadAxis::LeftStickX);
        assert!((full + 1.0).abs() < 1e-6);
        // Forward and back reach the game's pad rule (beyond half: faster /
        // stop), the left stick never does.
        let fwd = m.map(&right(0.0, 0.9), 0.01).axis(PadAxis::LeftStickY);
        assert!(fwd > 0.5 + 0.15, "{fwd}");
        let back = m.map(&right(0.0, -0.9), 0.01).axis(PadAxis::LeftStickY);
        assert!(back < -0.65, "{back}");
        let left = state(|s| s.set(Input::LeftStick, InputValue::Stick([0.9, 0.9])));
        let f = m.map(&left, 0.01);
        assert_eq!(f.axis(PadAxis::LeftStickX), 0.0);
        assert_eq!(f.axis(PadAxis::LeftStickY), 0.0);
        assert_eq!(
            f.button(PadButton::DPadUp),
            0.0,
            "no D-pad outside the menu"
        );
        // … it is the free right stick then.
        assert!(f.axis(PadAxis::RightStickY) > 0.6);
        assert_eq!(dead_zone([0.0, 0.0]), [0.0, 0.0]);
        assert_eq!(dead_zone([0.15, 0.0]), [0.0, 0.0]);
    }

    /// Q10: with the menu open the left stick moves (D-pad) and its click
    /// confirms.
    #[test]
    fn in_the_menu_the_left_stick_moves_and_its_click_confirms() {
        let mut m = PadMapper {
            mode: PadMode::Menu,
            ..Default::default()
        };
        let click = state(|s| s.set(Input::LeftStickClick, InputValue::Button(true)));
        let f = m.map(&click, 0.01);
        assert_eq!(f.button(PadButton::South), 1.0, "confirm");
        assert_eq!(f.button(PadButton::LeftThumb), 0.0, "not the Strava key");
        let down = state(|s| s.set(Input::LeftStick, InputValue::Stick([0.0, -0.9])));
        let f = m.map(&down, 0.01);
        assert_eq!(f.button(PadButton::DPadDown), 1.0);
        assert_eq!(f.axis(PadAxis::RightStickY), 0.0);
        // Closed again: the click is L3 (the Strava recording).
        m.mode = PadMode::Ride;
        let f = m.map(&click, 0.01);
        assert_eq!(f.button(PadButton::LeftThumb), 1.0);
        assert_eq!(f.button(PadButton::South), 0.0);
    }

    /// Stick flicks are D-pad presses with hysteresis (the left stick in the
    /// menu).
    #[test]
    fn the_left_stick_flicks_the_dpad() {
        let mut m = PadMapper {
            mode: PadMode::Menu,
            ..Default::default()
        };
        let up = |y: f32| state(|s| s.set(Input::LeftStick, InputValue::Stick([0.0, y])));
        assert_eq!(m.map(&up(0.6), 0.01).button(PadButton::DPadUp), 0.0);
        assert_eq!(m.map(&up(0.8), 0.01).button(PadButton::DPadUp), 1.0);
        // Held until below the release level.
        assert_eq!(m.map(&up(0.5), 0.01).button(PadButton::DPadUp), 1.0);
        assert_eq!(m.map(&up(0.3), 0.01).button(PadButton::DPadUp), 0.0);
        let f = m.map(&up(-0.9), 0.01);
        assert_eq!(f.button(PadButton::DPadDown), 1.0);
        assert_eq!(f.button(PadButton::DPadUp), 0.0);
        let left = state(|s| s.set(Input::LeftStick, InputValue::Stick([-0.95, 0.0])));
        let f = m.map(&left, 0.01);
        assert_eq!(f.button(PadButton::DPadLeft), 1.0);
        assert_eq!(f.button(PadButton::DPadRight), 0.0);
    }

    /// Both grips held 0.6 s recentre once per squeeze.
    #[test]
    fn both_grips_held_recentre_once() {
        let mut m = PadMapper::default();
        let grips = |l: f32, r: f32| {
            state(|s| {
                s.set(Input::LeftGrip, InputValue::Value(l));
                s.set(Input::RightGrip, InputValue::Value(r));
            })
        };
        let mut fired = 0;
        for _ in 0..100 {
            fired += usize::from(m.map(&grips(1.0, 0.9), 0.014).recentre);
        }
        assert_eq!(fired, 1, "once while held");
        assert!(!m.map(&grips(1.0, 0.2), 0.014).recentre);
        // One grip alone never recentres.
        let mut fired = 0;
        for _ in 0..100 {
            fired += usize::from(m.map(&grips(1.0, 0.0), 0.014).recentre);
        }
        assert_eq!(fired, 0);
        // A short squeeze does not either.
        let mut m = PadMapper::default();
        let mut fired = 0;
        for _ in 0..30 {
            fired += usize::from(m.map(&grips(1.0, 1.0), 0.014).recentre);
        }
        assert_eq!(fired, 0, "0.42 s is too short");
    }

    /// WebXR (14I W2): with `exits_on_left_stick` the left stick's
    /// sideways flicks are the D-pad's left / right while riding (the
    /// junction exits, Delete / Page Down) and not the free stick's X; in
    /// the menu it moves through the menu as before.
    #[test]
    fn the_left_stick_takes_the_exits_when_asked() {
        let mut m = PadMapper {
            exits_on_left_stick: true,
            ..Default::default()
        };
        let left = state(|s| s.set(Input::LeftStick, InputValue::Stick([-0.9, 0.0])));
        let f = m.map(&left, 0.014);
        assert_eq!(f.button(PadButton::DPadLeft), 1.0);
        assert_eq!(f.button(PadButton::DPadRight), 0.0);
        assert_eq!(f.axis(PadAxis::RightStickX), 0.0);
        // Released: no exit held; then right.
        let rest = state(|_| {});
        assert_eq!(m.map(&rest, 0.014).button(PadButton::DPadLeft), 0.0);
        let right = state(|s| s.set(Input::LeftStick, InputValue::Stick([0.8, 0.1])));
        assert_eq!(m.map(&right, 0.014).button(PadButton::DPadRight), 1.0);
        // The stick's Y stays free while riding (no D-pad up / down).
        let up = state(|s| s.set(Input::LeftStick, InputValue::Stick([0.0, 0.9])));
        let f = m.map(&up, 0.014);
        assert_eq!(f.button(PadButton::DPadUp), 0.0);
        assert!(f.axis(PadAxis::RightStickY) > 0.8);
        // Without the option the sideways stick is the free stick only.
        let mut plain = PadMapper::default();
        let f = plain.map(&left, 0.014);
        assert_eq!(f.button(PadButton::DPadLeft), 0.0);
        assert!(f.axis(PadAxis::RightStickX) < -0.8);
        // The menu open: the D-pad in every direction, as before.
        m.mode = PadMode::Menu;
        assert_eq!(m.map(&up, 0.014).button(PadButton::DPadUp), 1.0);
    }

    /// 14I (2026-12-20): on a globe page the right stick, the triggers
    /// and A are the globe's – the gamepad gets none of them (no steering,
    /// no list move, no confirm) – while the left stick, its click and B
    /// work the list.
    #[test]
    fn a_globe_page_gives_the_right_stick_triggers_and_a_to_the_globe() {
        let mut m = PadMapper {
            mode: PadMode::Globe,
            ..Default::default()
        };
        let s = state(|s| {
            s.set(Input::RightStick, InputValue::Stick([0.9, -0.6]));
            s.set(Input::RightTrigger, InputValue::Value(0.8));
            s.set(Input::LeftTrigger, InputValue::Value(0.3));
            s.set(Input::A, InputValue::Button(true));
            s.set(Input::Y, InputValue::Button(true));
        });
        let f = m.map(&s, 0.014);
        assert_eq!(f.axis(PadAxis::LeftStickX), 0.0, "no steering");
        assert_eq!(f.axis(PadAxis::LeftStickY), 0.0, "no power, no list move");
        assert_eq!(f.button(PadButton::RightTrigger2), 0.0);
        assert_eq!(f.button(PadButton::LeftTrigger2), 0.0);
        assert_eq!(f.button(PadButton::South), 0.0, "A picks on the globe");
        assert_eq!(f.button(PadButton::North), 0.0);
        let g = globe_sticks(&s);
        assert!(g.turn[0] > 0.7 && g.turn[1] < -0.4, "{g:?}");
        assert!((g.zoom - 0.5).abs() < 1e-6);
        assert!(g.pick);
        // The list: the left stick flicks, its click confirms, B is back.
        let list = state(|s| {
            s.set(Input::LeftStick, InputValue::Stick([0.0, -0.9]));
            s.set(Input::LeftStickClick, InputValue::Button(true));
            s.set(Input::B, InputValue::Button(true));
        });
        let f = m.map(&list, 0.014);
        assert_eq!(f.button(PadButton::DPadDown), 1.0);
        assert_eq!(f.button(PadButton::South), 1.0);
        assert_eq!(f.button(PadButton::East), 1.0);
        // A resting thumb does not turn; inactive controllers give nothing.
        let rest = state(|s| s.set(Input::RightStick, InputValue::Stick([0.1, 0.05])));
        assert_eq!(globe_sticks(&rest).turn, [0.0, 0.0]);
        let mut off = s;
        off.active = false;
        assert_eq!(globe_sticks(&off), GlobeSticks::default());
        // Back in the plain menu A confirms (the right stick stays off:
        // stage 2); closed, the right stick rides again.
        m.mode = PadMode::Menu;
        let f = m.map(&s, 0.014);
        assert_eq!(f.axis(PadAxis::LeftStickX), 0.0);
        assert_eq!(f.button(PadButton::South), 1.0);
        m.mode = PadMode::Ride;
        let f = m.map(&s, 0.014);
        assert!(f.axis(PadAxis::LeftStickX) > 0.8);
    }

    /// Stage 2 (the laser pointer): with the menu open the right stick no
    /// longer rides or moves the focus (stage 1 left it riding, and the
    /// gamepad's left stick moved the focus too), and the triggers are the
    /// pointer's click – neither reaches the gamepad.
    #[test]
    fn in_the_menu_the_right_stick_and_the_triggers_leave_the_gamepad() {
        let mut m = PadMapper {
            mode: PadMode::Menu,
            ..Default::default()
        };
        let s = state(|s| {
            s.set(Input::RightStick, InputValue::Stick([0.9, -0.9]));
            s.set(Input::RightTrigger, InputValue::Value(1.0));
            s.set(Input::LeftTrigger, InputValue::Value(1.0));
        });
        for _ in 0..3 {
            let f = m.map(&s, 0.014);
            assert_eq!(f.axis(PadAxis::LeftStickX), 0.0, "no steering");
            assert_eq!(f.axis(PadAxis::LeftStickY), 0.0, "no power");
            assert_eq!(f.button(PadButton::DPadDown), 0.0, "no focus move");
            assert_eq!(f.button(PadButton::RightTrigger2), 0.0);
            assert_eq!(f.button(PadButton::LeftTrigger2), 0.0);
        }
        // The menu closed: they ride again.
        m.mode = PadMode::Ride;
        let f = m.map(&s, 0.014);
        assert!(f.axis(PadAxis::LeftStickX) > 0.6);
        assert_eq!(f.button(PadButton::RightTrigger2), 1.0);
    }

    /// Stage 2 on the globe: the pointing hand's trigger never zooms (it
    /// grabs and clicks); the other trigger zooms as in stage 1; with the
    /// dot on the globe the right stick's y zooms and only its x spins.
    /// Without a ray on the panel it is stage 1.
    #[test]
    fn the_pointing_hands_trigger_grabs_and_the_stick_zooms_on_the_globe() {
        let s = state(|s| {
            s.set(Input::RightStick, InputValue::Stick([0.9, 0.9]));
            s.set(Input::RightTrigger, InputValue::Value(1.0));
            s.set(Input::LeftTrigger, InputValue::Value(0.0));
        });
        assert_eq!(globe_sticks_pointing(&s, None, false), globe_sticks(&s));
        let g = globe_sticks_pointing(&s, Some(Hand::Right), false);
        assert_eq!(g.zoom, 0.0, "the right trigger is the click: {g:?}");
        assert!(g.turn[1] > 0.7, "off the globe the stick still tilts");
        let g = globe_sticks_pointing(&s, Some(Hand::Right), true);
        assert!(g.zoom > 0.7 && g.turn[1] == 0.0 && g.turn[0] > 0.7, "{g:?}");
        // The left hand points: the right trigger zooms in again, the left
        // one is the click.
        let l = state(|s| {
            s.set(Input::RightTrigger, InputValue::Value(0.5));
            s.set(Input::LeftTrigger, InputValue::Value(1.0));
        });
        let g = globe_sticks_pointing(&l, Some(Hand::Left), false);
        assert!((g.zoom - 0.5).abs() < 1e-6, "{g:?}");
        let g = globe_sticks_pointing(&l, Some(Hand::Right), false);
        assert!(
            (g.zoom + 1.0).abs() < 1e-6,
            "the left trigger zooms out: {g:?}"
        );
    }

    /// 14I: in the workshop the sticks are as on a gamepad – the left
    /// stick chooses (the pad's left stick), the right stick turns the view
    /// (the pad's right stick); no D-pad flicks, no exits.
    #[test]
    fn a_scene_gets_the_sticks_as_on_a_gamepad() {
        let mut m = PadMapper {
            mode: PadMode::Scene,
            exits_on_left_stick: true,
            ..Default::default()
        };
        let s = state(|s| {
            s.set(Input::LeftStick, InputValue::Stick([-0.9, 0.0]));
            s.set(Input::RightStick, InputValue::Stick([0.0, 0.9]));
        });
        let f = m.map(&s, 0.014);
        assert!(f.axis(PadAxis::LeftStickX) < -0.8);
        assert_eq!(f.axis(PadAxis::LeftStickY), 0.0);
        assert!(f.axis(PadAxis::RightStickY) > 0.8);
        assert_eq!(f.button(PadButton::DPadLeft), 0.0);
    }

    #[test]
    fn changes_name_what_moved() {
        let a = state(|_| {});
        let b = state(|s| {
            s.set(Input::A, InputValue::Button(true));
            s.set(Input::RightTrigger, InputValue::Value(0.74));
            s.set(Input::LeftStick, InputValue::Stick([0.0, 0.98]));
        });
        assert_eq!(
            b.changes(&a),
            "button_a down, trigger_right 0.75, stick_left (0.00, 1.00)"
        );
        assert_eq!(b.changes(&b), "");
        // Small analog noise is not a change.
        let mut c = b;
        c.set(Input::RightTrigger, InputValue::Value(0.76));
        assert_eq!(c.changes(&b), "");
        assert_eq!(ControllerState::default().changes(&a), "inactive");
    }
}
