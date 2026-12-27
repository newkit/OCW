//! The workshop's input (spec §3.2.2, §14 Phase 4, 4A/4B): keyboard,
//! mouse, gamepad and touch mapped onto abstract [`Act`]s, pure. The
//! scene model sees only actions, so it is tested once with actions and
//! once per device.
//!
//! | Action | Keyboard | Mouse | Gamepad | Touch |
//! |---|---|---|---|---|
//! | Move | arrows | hover | D-pad, left stick | – |
//! | Confirm | Enter, Space | left click | South | tap |
//! | Back | Esc, Backspace | right click | East | two-finger tap, ‹ Back button |
//! | Race number | 0 – 9, Backspace, Delete (none), ← / → held | ‹ ›, the on-screen keys | D-pad, left stick held | ‹ ›, the on-screen keys |
//! | Slot ± | Q / E, PgUp / PgDn | – | LB / RB | ‹ › in the picker |
//! | Choose (focus) | arrows | hover | left stick, D-pad | – |
//! | Go there / open | Enter | click | A | tap |
//! | Compare | C | middle click | North | long press |
//! | Action (buy …) | X | – | West | the card's buttons |
//! | Turn the camera | W A S D, I J K L, Shift + arrows | drag | right stick | one-finger drag |
//! | Zoom | + / − | wheel | RT / LT | pinch |
//! | Reset view | Home | – | R3 | double tap |
//! | Cycle bikes | ← / → | – | D-pad | swipe |

use bevy::input::keyboard::KeyCode;
use bevy::input::{ButtonInput, mouse::MouseButton};
use bevy::math::Vec2;

/// An abstract workshop action.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Act {
    Left,
    Right,
    Up,
    Down,
    Confirm,
    Back,
    SlotPrev,
    SlotNext,
    /// The dressing room's tabs (4C *Dressing room*, v7.96): the previous
    /// / next tab (Shift+Tab / Tab, LT / RT), a tab clicked or tapped, a
    /// slot of the open tab clicked or tapped.
    SectionPrev,
    SectionNext,
    Section(usize),
    Tab(usize),
    /// Secondary: pin / unpin a part for comparing.
    Compare,
    /// Tertiary: the focused row's action (buy, equip, sell …).
    Action,
    /// Turn the stand view (rad: yaw, pitch); with a flick's frame time.
    Orbit(Vec2, f32),
    /// Zoom steps (positive = closer).
    Zoom(f32),
    ResetView,
    /// The pointer moved to this window position (logical px).
    Point(Vec2),
    /// Click / tap at this position.
    Activate(Vec2),
    /// A horizontal swipe: −1 left, +1 right (cycles the bikes).
    Swipe(i32),
    /// The pointer is over picker row `i` / clicked it (the panel's UI).
    Row(usize),
    RowClick(usize),
    /// The pointer left the rows (spec 4R: a preview ends, the saved
    /// choice is shown again).
    RowLeave,
    /// The pointer is over swatch `i` of a kit picker's colour row /
    /// clicked or tapped it (4N Q30 (a)).
    Swatch(usize),
    SwatchClick(usize),
    /// ‹ / › of the jersey designer's row `i` clicked or tapped (−1, +1).
    RowStep(usize, i32),
    /// *Up* / *Down* of a list too long for the panel: row `i` next.
    RowShow(usize),
    /// A digit typed (the race number, 4C *Race number*).
    Digit(u8),
    /// Backspace: the race number's last digit; elsewhere [`Act::Back`].
    Erase,
    /// Delete, the on-screen *none*: no race number.
    NoNumber,
    /// The on-screen *OK*: the number as typed.
    NumberOk,
    /// ← / → held on the race number ([`HoldRepeat`]).
    Hold(HoldStep),
    /// Dialog button `i` was clicked / tapped.
    Button(usize),
    /// The on-screen ‹ Back button (touch mode, spec §3.2.2).
    BackButton,
    /// Fly to station `i` of the room (`model::Station::ALL`: overview,
    /// bike wall, stand, bench, mirror; scripts – the devices select the
    /// stations in view).
    Station(usize),
    /// To the photo wall (spec 14 Phase 4, 4P W-P5: `workshop photos`).
    PhotoWall,
    /// The stand's and the room's "Dressing room ›": straight into the
    /// dressing room (spec 4C *To the dressing room*).
    ToDressing,
    /// The garage door's "Go Ride! 🚴🏻": out of the workshop, riding
    /// (spec 4C *Go Ride*).
    GoRide,
    /// Straight to the bench catalogue (spec 4D; console scripts): from
    /// the bench, or from the "+" hook.
    Catalogue {
        plus: bool,
    },
}

/// The device of the last meaningful input: the hint bar's glyphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActiveInput {
    #[default]
    Keyboard,
    Mouse,
    Gamepad,
    Touch,
}

/// Orbit speed of the keys (rad per second held).
pub const KEY_ORBIT_RAD_S: f32 = 1.6;
/// Mouse / touch drag orbit (rad per logical px).
pub const DRAG_RAD_PER_PX: f32 = 0.006;
/// Right-stick orbit at full deflection (rad/s).
pub const STICK_ORBIT_RAD_S: f32 = 2.2;
/// Stick deflection that counts.
pub const DEAD_ZONE: f32 = 0.2;
/// Mouse motion under this does not switch to mouse hints (px).
pub const MOUSE_NUDGE_PX: f32 = 4.0;

/// The digits' keys, 0 … 9: the row over the letters and the number pad.
const DIGITS: [[KeyCode; 2]; 10] = [
    [KeyCode::Digit0, KeyCode::Numpad0],
    [KeyCode::Digit1, KeyCode::Numpad1],
    [KeyCode::Digit2, KeyCode::Numpad2],
    [KeyCode::Digit3, KeyCode::Numpad3],
    [KeyCode::Digit4, KeyCode::Numpad4],
    [KeyCode::Digit5, KeyCode::Numpad5],
    [KeyCode::Digit6, KeyCode::Numpad6],
    [KeyCode::Digit7, KeyCode::Numpad7],
    [KeyCode::Digit8, KeyCode::Numpad8],
    [KeyCode::Digit9, KeyCode::Numpad9],
];

/// One step of a held ← / →: its direction, by one or to the next ten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoldStep {
    pub dir: i32,
    pub tens: bool,
}

/// ← / → held on the race number (keys, D-pad, left stick; 4C *Race
/// number*): after [`HOLD_DELAY_S`] a step every [`HOLD_EVERY_S`], the
/// first [`HOLD_ONES`] by one, then from ten to ten – 1 to 999 in about
/// ten seconds. The press itself is the usual [`Act::Left`] / `Right`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HoldRepeat {
    dir: i32,
    wait_s: f32,
    steps: u32,
}

pub const HOLD_DELAY_S: f32 = 0.45;
pub const HOLD_EVERY_S: f32 = 0.09;
pub const HOLD_ONES: u32 = 10;

impl HoldRepeat {
    /// The steps of this frame while `dir` (−1, 0, 1) is held.
    pub fn update(&mut self, dir: i32, dt: f32) -> Vec<Act> {
        if dir != self.dir {
            *self = Self {
                dir,
                wait_s: HOLD_DELAY_S,
                steps: 0,
            };
            return Vec::new();
        }
        let mut out = Vec::new();
        if dir == 0 {
            return out;
        }
        self.wait_s -= dt;
        // (A long frame does not run away.)
        while self.wait_s <= 0.0 && out.len() < 4 {
            self.wait_s += HOLD_EVERY_S;
            out.push(Act::Hold(HoldStep {
                dir,
                tens: self.steps >= HOLD_ONES,
            }));
            self.steps += 1;
        }
        out
    }
}

/// Which way ← / → are held now: the arrow keys (not with Shift: the
/// camera), a gamepad's D-pad or its left stick.
pub fn held_dir<'a>(
    keys: Option<&ButtonInput<KeyCode>>,
    pads: impl Iterator<Item = &'a bevy::input::gamepad::Gamepad>,
) -> i32 {
    use bevy::input::gamepad::{GamepadAxis as A, GamepadButton as B};
    let sign = |l: bool, r: bool| i32::from(r) - i32::from(l);
    let mut dir = keys.map_or(0, |k| {
        if k.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]) {
            0
        } else {
            sign(
                k.pressed(KeyCode::ArrowLeft),
                k.pressed(KeyCode::ArrowRight),
            )
        }
    });
    for p in pads {
        let x = p.get(A::LeftStickX).unwrap_or(0.0);
        let y = p.get(A::LeftStickY).unwrap_or(0.0);
        let stick = x.abs() > 0.6 && x.abs() > y.abs();
        dir += sign(
            p.pressed(B::DPadLeft) || (stick && x < 0.0),
            p.pressed(B::DPadRight) || (stick && x > 0.0),
        );
    }
    dir.signum()
}

/// The keyboard's actions this frame (`dt`: frame time, for held keys).
pub fn keyboard(keys: &ButtonInput<KeyCode>, dt: f32) -> Vec<Act> {
    let tap = |k: KeyCode| keys.just_pressed(k);
    let any = |k: &[KeyCode]| keys.any_just_pressed(k.iter().copied());
    let held = |k: KeyCode| keys.pressed(k);
    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    let mut out = Vec::new();
    if !shift {
        for (k, a) in [
            (KeyCode::ArrowLeft, Act::Left),
            (KeyCode::ArrowRight, Act::Right),
            (KeyCode::ArrowUp, Act::Up),
            (KeyCode::ArrowDown, Act::Down),
        ] {
            if tap(k) {
                out.push(a);
            }
        }
    }
    if any(&[KeyCode::Enter, KeyCode::NumpadEnter, KeyCode::Space]) {
        out.push(Act::Confirm);
    }
    if tap(KeyCode::Escape) {
        out.push(Act::Back);
    }
    if tap(KeyCode::Backspace) {
        out.push(Act::Erase);
    }
    if tap(KeyCode::Delete) {
        out.push(Act::NoNumber);
    }
    for (d, k) in DIGITS.iter().enumerate() {
        if any(k) {
            out.push(Act::Digit(d as u8));
        }
    }
    if any(&[KeyCode::KeyQ, KeyCode::PageUp]) {
        out.push(Act::SlotPrev);
    }
    if any(&[KeyCode::KeyE, KeyCode::PageDown]) {
        out.push(Act::SlotNext);
    }
    if tap(KeyCode::Tab) {
        out.push(if shift {
            Act::SectionPrev
        } else {
            Act::SectionNext
        });
    }
    if tap(KeyCode::KeyC) {
        out.push(Act::Compare);
    }
    if tap(KeyCode::KeyX) {
        out.push(Act::Action);
    }
    if tap(KeyCode::Home) {
        out.push(Act::ResetView);
    }
    // Orbit: I J K L, or Shift + arrows, while held.
    let axis = |neg: bool, pos: bool| f32::from(u8::from(pos)) - f32::from(u8::from(neg));
    // W A S D too (the user, 2026-12-01; free in the workshop: the ride's
    // A / W / S bindings act only in the ride's context).
    let yaw = axis(
        held(KeyCode::KeyJ) || held(KeyCode::KeyA) || (shift && held(KeyCode::ArrowLeft)),
        held(KeyCode::KeyL) || held(KeyCode::KeyD) || (shift && held(KeyCode::ArrowRight)),
    );
    let pitch = axis(
        held(KeyCode::KeyK) || held(KeyCode::KeyS) || (shift && held(KeyCode::ArrowDown)),
        held(KeyCode::KeyI) || held(KeyCode::KeyW) || (shift && held(KeyCode::ArrowUp)),
    );
    if yaw != 0.0 || pitch != 0.0 {
        out.push(Act::Orbit(
            Vec2::new(yaw, pitch) * KEY_ORBIT_RAD_S * dt,
            0.0,
        ));
    }
    let zoom = axis(
        held(KeyCode::Minus) || held(KeyCode::NumpadSubtract),
        held(KeyCode::Equal) || held(KeyCode::NumpadAdd),
    );
    if zoom != 0.0 {
        out.push(Act::Zoom(zoom * 4.0 * dt));
    }
    out
}

/// One gamepad's state, as far as the workshop needs it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Pad {
    pub south: bool,
    pub east: bool,
    pub north: bool,
    pub west: bool,
    pub lb: bool,
    pub rb: bool,
    pub r3: bool,
    pub dpad_left: bool,
    pub dpad_right: bool,
    pub dpad_up: bool,
    pub dpad_down: bool,
    /// Left stick (x right, y up) and right stick.
    pub left: Vec2,
    pub right: Vec2,
    /// Analog triggers (0 … 1).
    pub lt: f32,
    pub rt: f32,
    /// The triggers pressed this frame (the dressing room's tabs).
    pub lt_tap: bool,
    pub rt_tap: bool,
}

impl Pad {
    pub fn of(p: &bevy::input::gamepad::Gamepad) -> Self {
        use bevy::input::gamepad::{GamepadAxis as A, GamepadButton as B};
        let axis = |a| p.get(a).unwrap_or(0.0);
        Self {
            south: p.just_pressed(B::South),
            east: p.just_pressed(B::East),
            north: p.just_pressed(B::North),
            west: p.just_pressed(B::West),
            lb: p.just_pressed(B::LeftTrigger),
            rb: p.just_pressed(B::RightTrigger),
            r3: p.just_pressed(B::RightThumb),
            dpad_left: p.just_pressed(B::DPadLeft),
            dpad_right: p.just_pressed(B::DPadRight),
            dpad_up: p.just_pressed(B::DPadUp),
            dpad_down: p.just_pressed(B::DPadDown),
            left: Vec2::new(axis(A::LeftStickX), axis(A::LeftStickY)),
            right: Vec2::new(axis(A::RightStickX), axis(A::RightStickY)),
            lt: p.get(B::LeftTrigger2).unwrap_or(0.0),
            rt: p.get(B::RightTrigger2).unwrap_or(0.0),
            lt_tap: p.just_pressed(B::LeftTrigger2),
            rt_tap: p.just_pressed(B::RightTrigger2),
        }
    }

    /// Whether anything is pressed or deflected (the hint bar's device).
    pub fn active(&self) -> bool {
        self.south
            || self.east
            || self.north
            || self.west
            || self.lb
            || self.rb
            || self.r3
            || self.dpad_left
            || self.dpad_right
            || self.dpad_up
            || self.dpad_down
            || self.left.length() > DEAD_ZONE * 2.0
            || self.right.length() > DEAD_ZONE * 2.0
            || self.lt > DEAD_ZONE
            || self.rt > DEAD_ZONE
    }
}

/// The left stick as a direction step, once per push (it must come back
/// to the middle before the next).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StickLatch {
    pushed: bool,
}

impl StickLatch {
    pub fn update(&mut self, stick: Vec2) -> Option<Act> {
        if stick.length() < 0.35 {
            self.pushed = false;
            return None;
        }
        if self.pushed || stick.length() < 0.6 {
            return None;
        }
        self.pushed = true;
        Some(if stick.x.abs() > stick.y.abs() {
            if stick.x > 0.0 { Act::Right } else { Act::Left }
        } else if stick.y > 0.0 {
            Act::Up
        } else {
            Act::Down
        })
    }
}

/// A gamepad's actions this frame. The right stick orbits with the
/// shared feel of every right-stick camera (spec 3.2.6 C5: the radial
/// 0.15 dead zone, the expo curve, `controls.camera_sensitivity`,
/// `controls.invert_y`); its rate and limits stay the workshop's.
pub fn gamepad(
    p: &Pad,
    latch: &mut StickLatch,
    dt: f32,
    feel: &ocw_client::camera_stick::Feel,
) -> Vec<Act> {
    let mut out = Vec::new();
    for (on, a) in [
        (p.dpad_left, Act::Left),
        (p.dpad_right, Act::Right),
        (p.dpad_up, Act::Up),
        (p.dpad_down, Act::Down),
        (p.south, Act::Confirm),
        (p.east, Act::Back),
        (p.north, Act::Compare),
        (p.west, Act::Action),
        (p.lb, Act::SlotPrev),
        (p.rb, Act::SlotNext),
        (p.lt_tap, Act::SectionPrev),
        (p.rt_tap, Act::SectionNext),
        (p.r3, Act::ResetView),
    ] {
        if on {
            out.push(a);
        }
    }
    out.extend(latch.update(p.left));
    let shaped = ocw_client::camera_stick::shape(p.right.x, p.right.y);
    if shaped != (0.0, 0.0) {
        let (x, y) = feel.look(shaped);
        out.push(Act::Orbit(Vec2::new(x, y) * STICK_ORBIT_RAD_S * dt, 0.0));
    }
    let zoom = p.rt - p.lt;
    if zoom.abs() > DEAD_ZONE {
        out.push(Act::Zoom(zoom * 4.0 * dt));
    }
    out
}

/// The mouse this frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Mouse {
    /// Cursor position (logical px), if over the window.
    pub at: Option<Vec2>,
    pub moved: Vec2,
    pub wheel: f32,
}

/// The mouse's actions: hover (only when it moved), clicks (a left
/// press-and-release without dragging), left drag = orbit, wheel = zoom,
/// right click = back, middle click = compare.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MouseState {
    /// Dragged since the left button went down (px).
    dragged: f32,
}

impl MouseState {
    pub fn update(&mut self, buttons: &ButtonInput<MouseButton>, m: Mouse, dt: f32) -> Vec<Act> {
        let mut out = Vec::new();
        let Some(at) = m.at else {
            return out;
        };
        if buttons.just_pressed(MouseButton::Left) {
            self.dragged = 0.0;
        }
        if buttons.pressed(MouseButton::Left) && m.moved != Vec2::ZERO {
            self.dragged += m.moved.length();
            if self.dragged > 6.0 {
                out.push(Act::Orbit(
                    Vec2::new(-m.moved.x, m.moved.y) * DRAG_RAD_PER_PX,
                    dt,
                ));
            }
        } else if m.moved.length() > 0.0 {
            out.push(Act::Point(at));
        }
        if buttons.just_released(MouseButton::Left) && self.dragged <= 6.0 {
            out.push(Act::Activate(at));
        }
        if buttons.just_pressed(MouseButton::Right) {
            out.push(Act::Back);
        }
        if buttons.just_pressed(MouseButton::Middle) {
            out.push(Act::Compare);
        }
        if m.wheel != 0.0 {
            out.push(Act::Zoom(m.wheel));
        }
        out
    }
}

/// A touch event for the recogniser.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Touch {
    Down { id: u64, at: Vec2, t: f64 },
    Move { id: u64, at: Vec2, t: f64 },
    Up { id: u64, at: Vec2, t: f64 },
}

/// Tap / double tap / long press / drag / swipe / pinch / two-finger tap
/// (spec §3.2.2 *Gesture recogniser*), pure.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Gestures {
    fingers: Vec<(u64, Vec2, Vec2, f64)>,
    /// The touch is a drag (moved beyond 10 px) or became something else.
    dragging: bool,
    long_pressed: bool,
    two_finger: bool,
    pinch_dist: Option<f32>,
    last_tap: Option<(Vec2, f64)>,
    /// The last move: position and time (the swipe speed).
    last_move: Option<(Vec2, f64)>,
    velocity: Vec2,
}

/// Movement under this is still a tap (px; a finger on a phone wobbles).
pub const TAP_SLOP_PX: f32 = 14.0;
/// A tap's longest press (s): a real finger on a phone at a low frame
/// rate takes longer than a mouse click (v7.96: taps on the body did
/// nothing on a phone).
pub const TAP_MAX_S: f64 = 0.45;
pub const LONG_PRESS_S: f64 = 0.6;
/// A drag released faster than this is a swipe (px / ms).
pub const SWIPE_PX_MS: f32 = 0.5;

impl Gestures {
    #[cfg(test)]
    pub fn fingers(&self) -> usize {
        self.fingers.len()
    }

    /// The actions of one touch event.
    pub fn event(&mut self, e: Touch) -> Vec<Act> {
        let mut out = Vec::new();
        match e {
            Touch::Down { id, at, t } => {
                // A finger whose lift was never seen (its id comes down
                // again): it is not still on the glass.
                self.fingers.retain(|f| f.0 != id);
                if self.fingers.is_empty() {
                    self.dragging = false;
                    self.long_pressed = false;
                    self.two_finger = false;
                    self.velocity = Vec2::ZERO;
                }
                self.fingers.push((id, at, at, t));
                self.last_move = Some((at, t));
                if self.fingers.len() == 2 {
                    self.two_finger = true;
                    self.pinch_dist = Some(self.fingers[0].2.distance(self.fingers[1].2));
                }
                if self.fingers.len() > 2 {
                    // A third finger cancels.
                    self.dragging = true;
                    self.pinch_dist = None;
                }
            }
            Touch::Move { id, at, t } => {
                let Some(i) = self.fingers.iter().position(|f| f.0 == id) else {
                    return out;
                };
                let prev = self.fingers[i].2;
                self.fingers[i].2 = at;
                match self.fingers.len() {
                    1 => {
                        if at.distance(self.fingers[i].1) > TAP_SLOP_PX {
                            self.dragging = true;
                        }
                        if self.dragging && !self.long_pressed && !self.two_finger {
                            let d = at - prev;
                            if let Some((p, pt)) = self.last_move {
                                let ms = ((t - pt) * 1000.0).max(1.0) as f32;
                                self.velocity = (at - p) / ms;
                            }
                            out.push(Act::Orbit(Vec2::new(-d.x, d.y) * DRAG_RAD_PER_PX, 0.0));
                        }
                        self.last_move = Some((at, t));
                    }
                    2 => {
                        let d = self.fingers[0].2.distance(self.fingers[1].2);
                        if let Some(before) = self.pinch_dist
                            && before > 1.0
                            && (d - before).abs() > 2.0
                        {
                            out.push(Act::Zoom((d / before).ln() / 0.128));
                            self.pinch_dist = Some(d);
                            self.dragging = true;
                        }
                    }
                    _ => {}
                }
            }
            Touch::Up { id, at, t } => {
                let Some(i) = self.fingers.iter().position(|f| f.0 == id) else {
                    return out;
                };
                let (_, start, _, t0) = self.fingers.remove(i);
                if self.two_finger {
                    if self.fingers.is_empty() && !self.dragging && t - t0 < TAP_MAX_S * 2.0 {
                        out.push(Act::Back);
                    }
                    if self.fingers.is_empty() {
                        self.two_finger = false;
                    }
                    return out;
                }
                if self.long_pressed {
                    return out;
                }
                if !self.dragging && t - t0 < TAP_MAX_S && at.distance(start) <= TAP_SLOP_PX {
                    let double = self
                        .last_tap
                        .is_some_and(|(p, pt)| t - pt < TAP_MAX_S && p.distance(at) < 20.0);
                    if double {
                        self.last_tap = None;
                        out.push(Act::ResetView);
                    } else {
                        self.last_tap = Some((at, t));
                        out.push(Act::Activate(at));
                    }
                } else if self.dragging {
                    let v = self.velocity;
                    if v.x.abs() > SWIPE_PX_MS && v.x.abs() > v.y.abs() * 1.5 {
                        out.push(Act::Swipe(if v.x > 0.0 { 1 } else { -1 }));
                    }
                }
            }
        }
        out
    }

    /// Forgets the fingers the window no longer has down (`down(id)`:
    /// Bevy's `Touches`): a lift the scene did not see – while another
    /// input context had the touches, or a dropped event – must not leave
    /// a phantom finger that turns every later tap into a second finger
    /// (no tap, no pinch; the browser test at the stand, 2026-12-02).
    pub fn forget_lifted(&mut self, down: impl Fn(u64) -> bool) {
        self.fingers.retain(|f| down(f.0));
        if self.fingers.len() < 2 {
            self.pinch_dist = None;
        }
    }

    /// Called every frame: a finger held still for [`LONG_PRESS_S`] is a
    /// long press (compare).
    pub fn tick(&mut self, now: f64) -> Vec<Act> {
        if self.fingers.len() == 1 && !self.dragging && !self.long_pressed {
            let (_, start, at, t0) = self.fingers[0];
            if now - t0 >= LONG_PRESS_S && at.distance(start) <= TAP_SLOP_PX {
                self.long_pressed = true;
                return vec![Act::Compare];
            }
        }
        Vec::new()
    }
}

/// The hint bar's text for `device` in the scene state `ctx`: the active
/// device's two or three controls only (the user, 2026-12-01: one model
/// for every device – turn the camera, choose an item, select it; "Drag:
/// turn · Tap: go there", "WASD: turn · Arrows: choose · Enter: go",
/// "R-stick: turn · L-stick: choose · Ⓐ go"). `own_back`: the scene has
/// its own ‹ Back (off with the page's way back, the browser's `?open=`:
/// no "‹ Back" – a tap beside goes back a step; in the room there is
/// nothing to go back to).
pub fn hint(device: ActiveInput, ctx: HintCtx, own_back: bool) -> String {
    use ActiveInput::*;
    use HintCtx::*;
    let touch_back = if own_back {
        "‹ Back"
    } else {
        "Tap beside: back"
    };
    // The dressing room's way back to the room (spec 4C *Back to the
    // workshop*; the user's iPhone, 2026-12-02: "i cannot switch to the
    // workshop from there, how should that work?").
    let dress_back = if own_back {
        "‹ Back: workshop"
    } else {
        "Tap beside: back to the workshop"
    };
    let parts: Vec<&str> = match (device, ctx) {
        (Touch, Room | Corner) => vec!["Drag: turn", "Tap: go there"],
        (Touch, Stand) => vec!["Drag: turn", "Tap a marker", touch_back],
        (Touch, Dress) => vec!["Drag: turn", "Tap a marker", dress_back],
        (Touch, Picker) => vec!["Tap: choose", "Hold: compare", touch_back],
        (Touch, DressPicker) => vec!["Tap: choose", "‹ ›: items", touch_back],
        (Touch, Dialog) => vec!["Tap: choose", touch_back],
        (Touch, TryOn) => vec!["Drag: turn", touch_back],
        (Keyboard, Room | Corner) => vec!["WASD: turn", "Arrows: choose", "Enter: go"],
        (Keyboard, Stand) => vec!["WASD: turn", "Arrows: choose", "Enter: open"],
        (Keyboard, Dress) => vec!["WASD: turn", "Arrows, Enter: open", "Esc: workshop"],
        (Keyboard, Picker) => vec!["Arrows: choose", "Enter: select", "Esc: back"],
        (Keyboard, DressPicker) => vec!["Arrows: preview", "Enter: choose", "Esc: back"],
        (Keyboard, Dialog) => vec!["Enter: select", "Esc: back"],
        (Keyboard, TryOn) => vec!["WASD: turn", "Esc: back"],
        (Mouse, Room | Corner) => vec!["Drag: turn", "Click: go there"],
        (Mouse, Stand) => vec!["Drag: turn", "Click a marker"],
        (Mouse, Dress) => vec!["Click a marker", "Right click: workshop"],
        (Mouse, Picker) => vec!["Click: choose", "Right click: back"],
        (Mouse, DressPicker) => vec!["Hover: preview", "Click: choose", "Right click: back"],
        (Mouse, Dialog) => vec!["Click: choose"],
        (Mouse, TryOn) => vec!["Drag: turn", "Right click: back"],
        (Gamepad, Room | Corner) => vec!["R-stick: turn", "L-stick: choose", "Ⓐ go"],
        (Gamepad, Stand) => vec!["R-stick: turn", "L-stick: choose", "Ⓐ open"],
        (Gamepad, Dress) => vec!["R-stick: turn", "L-stick, Ⓐ: open", "Ⓑ workshop"],
        (Gamepad, Picker) => vec!["L-stick: choose", "Ⓐ select", "Ⓑ back"],
        (Gamepad, DressPicker) => vec!["L-stick: preview", "Ⓐ choose", "Ⓑ back"],
        (Gamepad, Dialog) => vec!["Ⓐ select", "Ⓑ back"],
        (Gamepad, TryOn) => vec!["R-stick: turn", "Ⓑ back"],
    };
    parts.join(" · ")
}

/// The hint bar's text in the start room (spec 3.2.8): [`hint`], and every
/// view says how it is left – in the room itself the way back to the list.
/// Touch has the ‹ Back button for it.
pub fn start_room_hint(device: ActiveInput, ctx: HintCtx) -> String {
    use ActiveInput::*;
    use HintCtx::*;
    let parts = match (device, ctx) {
        (Keyboard, Room) => ["WASD: turn", "Arrows, Enter: go", "Esc: list"],
        (Keyboard, Corner) => ["WASD: turn", "Arrows, Enter: go", "Esc: back"],
        (Keyboard, Stand) => ["WASD: turn", "Arrows, Enter: open", "Esc: back"],
        (Mouse, Room) => ["Drag: turn", "Click: go there", "Right click: list"],
        (Mouse, Corner) => ["Drag: turn", "Click: go there", "Right click: back"],
        (Mouse, Stand) => ["Drag: turn", "Click a marker", "Right click: back"],
        (Gamepad, Room) => ["R-stick: turn", "L-stick, Ⓐ: go", "Ⓑ list"],
        (Gamepad, Corner) => ["R-stick: turn", "L-stick, Ⓐ: go", "Ⓑ back"],
        (Gamepad, Stand) => ["R-stick: turn", "L-stick, Ⓐ: open", "Ⓑ back"],
        _ => return hint(device, ctx, true),
    };
    parts.join(" · ")
}

/// Which hints apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintCtx {
    Room,
    Stand,
    Picker,
    Dialog,
    Corner,
    /// The character editor (rider hotspots, slots, turning the rider).
    Dress,
    /// *Try on the bike*.
    TryOn,
    /// A picker open in the dressing room (the tabs stay).
    DressPicker,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(pressed: &[KeyCode]) -> ButtonInput<KeyCode> {
        let mut k = ButtonInput::default();
        for p in pressed {
            k.press(*p);
        }
        k
    }

    #[test]
    fn keyboard_maps_every_action() {
        let k = |p: &[KeyCode]| keyboard(&keys(p), 0.1);
        assert_eq!(k(&[KeyCode::ArrowLeft]), vec![Act::Left]);
        assert_eq!(k(&[KeyCode::ArrowDown]), vec![Act::Down]);
        assert_eq!(k(&[KeyCode::Enter]), vec![Act::Confirm]);
        assert_eq!(k(&[KeyCode::Space]), vec![Act::Confirm]);
        assert_eq!(k(&[KeyCode::Escape]), vec![Act::Back]);
        assert_eq!(k(&[KeyCode::KeyQ]), vec![Act::SlotPrev]);
        assert_eq!(k(&[KeyCode::PageDown]), vec![Act::SlotNext]);
        // W A S D turn the camera (the user, 2026-12-01: "allows rotating
        // the camera with mouse, gamepad right analog stick and keys"),
        // as I J K L and Shift + arrows.
        for (key, yaw, pitch) in [
            (KeyCode::KeyA, -1.0, 0.0),
            (KeyCode::KeyD, 1.0, 0.0),
            (KeyCode::KeyW, 0.0, 1.0),
            (KeyCode::KeyS, 0.0, -1.0),
        ] {
            let a = k(&[key]);
            let [Act::Orbit(d, _)] = a[..] else {
                panic!("{key:?}: {a:?}")
            };
            assert_eq!(
                (
                    d.x.signum() * f32::from(d.x != 0.0),
                    d.y.signum() * f32::from(d.y != 0.0)
                ),
                (yaw, pitch),
                "{key:?}"
            );
        }
        assert_eq!(k(&[KeyCode::KeyC]), vec![Act::Compare]);
        assert_eq!(k(&[KeyCode::KeyX]), vec![Act::Action]);
        assert_eq!(k(&[KeyCode::Home]), vec![Act::ResetView]);
        // Orbit: J / L yaw, I / K pitch; Shift + arrows too, not the moves.
        let Act::Orbit(d, _) = k(&[KeyCode::KeyL])[0] else {
            panic!()
        };
        assert!(d.x > 0.0 && d.y == 0.0);
        let a = k(&[KeyCode::ShiftLeft, KeyCode::ArrowUp]);
        assert!(
            matches!(a.as_slice(), [Act::Orbit(d, _)] if d.y > 0.0),
            "{a:?}"
        );
        assert!(matches!(k(&[KeyCode::Equal])[0], Act::Zoom(z) if z > 0.0));
        assert!(matches!(k(&[KeyCode::Minus])[0], Act::Zoom(z) if z < 0.0));
        // The dressing room's tabs (4C *Dressing room*, v7.96): Tab the
        // next, Shift+Tab the previous.
        assert_eq!(k(&[KeyCode::Tab]), vec![Act::SectionNext]);
        assert_eq!(
            k(&[KeyCode::ShiftLeft, KeyCode::Tab]),
            vec![Act::SectionPrev]
        );
    }

    /// The dressing room's tabs on the pad (4C *Dressing room*, v7.96):
    /// a pull of RT / LT steps the tabs (held, the analog zoom of the
    /// stand view goes on as before); the hint names every device's way.
    #[test]
    fn the_triggers_step_the_dressing_rooms_tabs() {
        let mut latch = StickLatch::default();
        let mut g = |p: Pad| gamepad(&p, &mut latch, 0.1, &Default::default());
        assert_eq!(
            g(Pad {
                rt_tap: true,
                ..Default::default()
            }),
            vec![Act::SectionNext]
        );
        assert_eq!(
            g(Pad {
                lt_tap: true,
                ..Default::default()
            }),
            vec![Act::SectionPrev]
        );
        for (device, words) in [
            (ActiveInput::Keyboard, "Esc: workshop"),
            (ActiveInput::Gamepad, "Ⓑ workshop"),
            (ActiveInput::Mouse, "Right click: workshop"),
            (ActiveInput::Touch, "‹ Back: workshop"),
        ] {
            assert!(
                hint(device, HintCtx::Dress, true).contains(words),
                "{device:?}"
            );
            // No tab strip any more: the hints never send the rider to one.
            assert!(!hint(device, HintCtx::Dress, true).contains("a tab"));
        }
    }

    #[test]
    fn gamepad_maps_every_action() {
        let mut latch = StickLatch::default();
        let mut g = |p: Pad| gamepad(&p, &mut latch, 0.1, &Default::default());
        assert_eq!(
            g(Pad {
                south: true,
                ..Default::default()
            }),
            vec![Act::Confirm]
        );
        assert_eq!(
            g(Pad {
                lb: true,
                ..Default::default()
            }),
            vec![Act::SlotPrev]
        );
        assert_eq!(
            g(Pad {
                east: true,
                ..Default::default()
            }),
            vec![Act::Back]
        );
        assert_eq!(
            g(Pad {
                north: true,
                ..Default::default()
            }),
            vec![Act::Compare]
        );
        assert_eq!(
            g(Pad {
                west: true,
                ..Default::default()
            }),
            vec![Act::Action]
        );
        assert_eq!(
            g(Pad {
                lb: true,
                ..Default::default()
            }),
            vec![Act::SlotPrev]
        );
        assert_eq!(
            g(Pad {
                rb: true,
                ..Default::default()
            }),
            vec![Act::SlotNext]
        );
        assert_eq!(
            g(Pad {
                dpad_right: true,
                ..Default::default()
            }),
            vec![Act::Right]
        );
        assert_eq!(
            g(Pad {
                r3: true,
                ..Default::default()
            }),
            vec![Act::ResetView]
        );
        // The left stick steps once per push.
        let push = Pad {
            left: Vec2::new(0.0, -0.9),
            ..Default::default()
        };
        assert_eq!(g(push), vec![Act::Down]);
        assert_eq!(g(push), vec![]);
        assert_eq!(g(Pad::default()), vec![]);
        assert_eq!(g(push), vec![Act::Down]);
        let a = g(Pad {
            right: Vec2::new(1.0, 0.0),
            rt: 1.0,
            ..Default::default()
        });
        assert!(matches!(a[0], Act::Orbit(d, _) if d.x > 0.0));
        assert!(matches!(a[1], Act::Zoom(z) if z > 0.0));
        // The shared feel (spec 3.2.6 C5): the radial dead zone (0.12 on
        // each axis is 0.17 off the centre: it moves), the sensitivity
        // scales the rate, invert Y turns the pitch round.
        let orbit = |right: Vec2, f: ocw_client::camera_stick::Feel| {
            gamepad(
                &Pad {
                    right,
                    ..Default::default()
                },
                &mut StickLatch::default(),
                0.1,
                &f,
            )
            .into_iter()
            .find_map(|a| match a {
                Act::Orbit(d, _) => Some(d),
                _ => None,
            })
        };
        let plain = ocw_client::camera_stick::Feel::default();
        assert_eq!(orbit(Vec2::new(0.14, 0.0), plain), None);
        assert!(orbit(Vec2::new(0.12, 0.12), plain).is_some());
        let full = orbit(Vec2::new(1.0, 0.0), plain).unwrap();
        assert!((full.x - STICK_ORBIT_RAD_S * 0.1).abs() < 1e-5);
        let double = ocw_client::camera_stick::Feel {
            sensitivity: 2.0,
            ..plain
        };
        assert!((orbit(Vec2::new(1.0, 0.0), double).unwrap().x - 2.0 * full.x).abs() < 1e-5);
        let inv = ocw_client::camera_stick::Feel {
            invert_y: true,
            ..plain
        };
        assert!(orbit(Vec2::new(0.0, 1.0), plain).unwrap().y > 0.0);
        assert!(orbit(Vec2::new(0.0, 1.0), inv).unwrap().y < 0.0);
        assert!(
            Pad {
                lt: 0.5,
                ..Default::default()
            }
            .active()
        );
        assert!(!Pad::default().active());
    }

    #[test]
    fn mouse_hover_click_drag_wheel() {
        let mut s = MouseState::default();
        let mut b = ButtonInput::<MouseButton>::default();
        let at = Vec2::new(100.0, 100.0);
        let m = |moved: Vec2, wheel: f32| Mouse {
            at: Some(at),
            moved,
            wheel,
        };
        // Resting: nothing; moving: hover.
        assert_eq!(s.update(&b, m(Vec2::ZERO, 0.0), 0.016), vec![]);
        assert_eq!(s.update(&b, m(Vec2::X, 0.0), 0.016), vec![Act::Point(at)]);
        // Press and release in place: a click.
        b.press(MouseButton::Left);
        assert_eq!(s.update(&b, m(Vec2::ZERO, 0.0), 0.016), vec![]);
        b.clear();
        b.release(MouseButton::Left);
        assert_eq!(
            s.update(&b, m(Vec2::ZERO, 0.0), 0.016),
            vec![Act::Activate(at)]
        );
        // A drag orbits and is no click.
        b.clear();
        b.press(MouseButton::Left);
        s.update(&b, m(Vec2::ZERO, 0.0), 0.016);
        b.clear();
        let a = s.update(&b, m(Vec2::new(30.0, 0.0), 0.0), 0.016);
        assert!(
            matches!(a[0], Act::Orbit(d, dt) if d.x < 0.0 && dt > 0.0),
            "{a:?}"
        );
        b.release(MouseButton::Left);
        assert!(
            !s.update(&b, m(Vec2::ZERO, 0.0), 0.016)
                .contains(&Act::Activate(at))
        );
        b.clear();
        b.press(MouseButton::Right);
        assert_eq!(s.update(&b, m(Vec2::ZERO, 0.0), 0.016), vec![Act::Back]);
        b.clear();
        b.press(MouseButton::Middle);
        assert_eq!(s.update(&b, m(Vec2::ZERO, 0.0), 0.016), vec![Act::Compare]);
        b.clear();
        assert_eq!(
            s.update(&b, m(Vec2::ZERO, 2.0), 0.016),
            vec![Act::Zoom(2.0)]
        );
    }

    fn down(id: u64, x: f32, t: f64) -> Touch {
        Touch::Down {
            id,
            at: Vec2::new(x, 300.0),
            t,
        }
    }
    fn mv(id: u64, x: f32, t: f64) -> Touch {
        Touch::Move {
            id,
            at: Vec2::new(x, 300.0),
            t,
        }
    }
    fn up(id: u64, x: f32, t: f64) -> Touch {
        Touch::Up {
            id,
            at: Vec2::new(x, 300.0),
            t,
        }
    }

    /// Regression (the browser test at the stand, 2026-12-02): a finger
    /// whose lift the scene missed made every later tap a second finger –
    /// no tap, no pinch. The window's own touches clear it, and the same id
    /// coming down again replaces it.
    #[test]
    fn a_missed_lift_leaves_no_phantom_finger() {
        let mut g = Gestures::default();
        g.event(down(0, 100.0, 0.0));
        // Its lift never arrives; the window has no finger down any more.
        g.forget_lifted(|_| false);
        assert_eq!(g.fingers(), 0);
        g.event(down(0, 200.0, 1.0));
        assert_eq!(
            g.event(up(0, 200.0, 1.1)),
            vec![Act::Activate(Vec2::new(200.0, 300.0))]
        );
        // The same id down again without its lift: still one finger, a tap.
        g.event(down(0, 100.0, 2.0));
        g.event(down(0, 150.0, 3.0));
        assert_eq!(g.fingers(), 1);
        assert_eq!(
            g.event(up(0, 150.0, 3.1)),
            vec![Act::Activate(Vec2::new(150.0, 300.0))]
        );
        // A real pinch is kept while both fingers are down.
        g.event(down(1, 100.0, 4.0));
        g.event(down(2, 200.0, 4.0));
        g.forget_lifted(|id| id == 1 || id == 2);
        assert_eq!(g.fingers(), 2);
        assert!(matches!(
            g.event(mv(2, 260.0, 4.1)).as_slice(),
            [Act::Zoom(_)]
        ));
    }

    #[test]
    fn touch_tap_double_tap_long_press() {
        let mut g = Gestures::default();
        assert_eq!(g.event(down(1, 100.0, 0.0)), vec![]);
        assert_eq!(
            g.event(up(1, 103.0, 0.1)),
            vec![Act::Activate(Vec2::new(103.0, 300.0))]
        );
        g.event(down(2, 104.0, 0.25));
        assert_eq!(
            g.event(up(2, 104.0, 0.3)),
            vec![Act::ResetView],
            "double tap"
        );
        // A slow tap is no tap; a long press compares (once).
        g.event(down(3, 400.0, 2.0));
        assert_eq!(g.tick(2.45), vec![]);
        assert_eq!(g.tick(2.65), vec![Act::Compare]);
        assert_eq!(g.tick(2.9), vec![]);
        assert_eq!(g.event(up(3, 400.0, 3.0)), vec![]);
    }

    #[test]
    fn touch_drag_orbits_and_a_fast_one_swipes() {
        let mut g = Gestures::default();
        g.event(down(1, 100.0, 0.0));
        let a = g.event(mv(1, 130.0, 0.05));
        assert!(matches!(a[0], Act::Orbit(d, _) if d.x < 0.0), "{a:?}");
        g.event(mv(1, 250.0, 0.1));
        assert_eq!(g.event(up(1, 260.0, 0.12)), vec![Act::Swipe(1)]);
        // A slow drag is no swipe.
        g.event(down(1, 500.0, 1.0));
        g.event(mv(1, 520.0, 1.2));
        g.event(mv(1, 540.0, 1.4));
        assert_eq!(g.event(up(1, 540.0, 1.5)), vec![]);
    }

    /// Pinch (the user, 2026-12-01): the zoom is the fingers' distance
    /// ratio, a finger lifting makes no orbit jump, three fingers never
    /// zoom.
    #[test]
    fn touch_pinch_ratio_lift_and_three_fingers() {
        let mut g = Gestures::default();
        g.event(down(1, 100.0, 0.0));
        g.event(down(2, 200.0, 0.01));
        // 100 → 200 px: ln 2 / 0.128 zoom steps (the orbit: × 0.88 each).
        let a = g.event(mv(2, 300.0, 0.05));
        assert_eq!(a.len(), 1);
        let Act::Zoom(z) = a[0] else { panic!("{a:?}") };
        assert!((z - 2f32.ln() / 0.128).abs() < 1e-4, "{z}");
        // Together again: farther.
        let a = g.event(mv(2, 150.0, 0.08));
        assert!(matches!(a[0], Act::Zoom(z) if z < 0.0), "{a:?}");
        // One finger lifts, the other moves on: no orbit, no zoom.
        assert_eq!(g.event(up(1, 100.0, 0.1)), vec![]);
        assert_eq!(g.event(mv(2, 400.0, 0.12)), vec![]);
        assert_eq!(g.event(up(2, 400.0, 0.14)), vec![]);
        // Three fingers: moving them never zooms.
        g.event(down(1, 100.0, 1.0));
        g.event(down(2, 200.0, 1.0));
        g.event(down(3, 300.0, 1.0));
        assert_eq!(g.event(mv(3, 500.0, 1.05)), vec![]);
        assert_eq!(g.event(mv(1, 0.0, 1.06)), vec![]);
    }

    #[test]
    fn touch_pinch_zooms_and_two_finger_tap_goes_back() {
        let mut g = Gestures::default();
        g.event(down(1, 100.0, 0.0));
        g.event(down(2, 200.0, 0.01));
        let a = g.event(mv(2, 300.0, 0.05));
        assert!(
            matches!(a[0], Act::Zoom(z) if z > 0.0),
            "spread = closer: {a:?}"
        );
        g.event(up(1, 100.0, 0.2));
        assert_eq!(g.event(up(2, 300.0, 0.21)), vec![], "a pinch is no tap");
        g.event(down(1, 100.0, 1.0));
        g.event(down(2, 200.0, 1.01));
        g.event(up(1, 100.0, 1.1));
        assert_eq!(g.event(up(2, 200.0, 1.12)), vec![Act::Back]);
        assert_eq!(g.fingers(), 0);
        // A third finger cancels.
        g.event(down(1, 100.0, 2.0));
        g.event(down(2, 200.0, 2.0));
        g.event(down(3, 300.0, 2.0));
        for id in [1, 2, 3] {
            assert_eq!(g.event(up(id, 100.0, 2.1)), vec![]);
        }
    }

    /// In the start room no view leaves the rider without a word for the
    /// way back; touch has its button.
    #[test]
    fn the_start_room_says_the_way_back() {
        use HintCtx::*;
        for (device, back) in [
            (ActiveInput::Keyboard, "Esc: "),
            (ActiveInput::Mouse, "Right click: "),
            (ActiveInput::Gamepad, "Ⓑ "),
        ] {
            for ctx in [Room, Stand, Picker, Corner, Dress, DressPicker, TryOn] {
                let h = start_room_hint(device, ctx);
                assert!(h.contains(back), "{device:?} {ctx:?}: {h}");
                assert!(h.split(" · ").count() <= 3, "{h}");
            }
            assert!(start_room_hint(device, Room).ends_with("list"));
        }
        assert_eq!(
            start_room_hint(ActiveInput::Touch, Room),
            hint(ActiveInput::Touch, Room, true)
        );
    }

    #[test]
    fn hints_follow_the_device() {
        // Two or three controls of the device in use (the user,
        // 2026-12-01): turn, choose, go.
        assert_eq!(
            hint(ActiveInput::Keyboard, HintCtx::Room, true),
            "WASD: turn · Arrows: choose · Enter: go"
        );
        assert_eq!(
            hint(ActiveInput::Gamepad, HintCtx::Room, true),
            "R-stick: turn · L-stick: choose · Ⓐ go"
        );
        assert_eq!(
            hint(ActiveInput::Touch, HintCtx::Room, true),
            "Drag: turn · Tap: go there"
        );
        assert_eq!(
            hint(ActiveInput::Mouse, HintCtx::Room, true),
            "Drag: turn · Click: go there"
        );
        for device in [
            ActiveInput::Keyboard,
            ActiveInput::Mouse,
            ActiveInput::Gamepad,
            ActiveInput::Touch,
        ] {
            for ctx in [
                HintCtx::Room,
                HintCtx::Stand,
                HintCtx::Picker,
                HintCtx::Dialog,
                HintCtx::Corner,
                HintCtx::Dress,
                HintCtx::DressPicker,
                HintCtx::TryOn,
            ] {
                let n = hint(device, ctx, true).split(" · ").count();
                assert!((1..=3).contains(&n), "{device:?} {ctx:?}");
            }
        }
        assert!(hint(ActiveInput::Touch, HintCtx::Picker, true).contains("Hold: compare"));
        // The page has the way back (`?open=`): no "‹ Back" anywhere.
        for ctx in [
            HintCtx::Room,
            HintCtx::Stand,
            HintCtx::Picker,
            HintCtx::Corner,
            HintCtx::Dress,
            HintCtx::DressPicker,
            HintCtx::TryOn,
        ] {
            let h = hint(ActiveInput::Touch, ctx, false);
            assert!(!h.contains("Back"), "{ctx:?}: {h}");
        }
        assert!(hint(ActiveInput::Touch, HintCtx::Stand, true).contains("‹ Back"));
        assert!(hint(ActiveInput::Touch, HintCtx::Stand, false).contains("Tap beside: back"));
        assert!(!hint(ActiveInput::Touch, HintCtx::Room, false).contains("beside"));
        // The dressing room says how to get back to the workshop (the
        // user's iPhone, 2026-12-02).
        assert!(
            hint(ActiveInput::Touch, HintCtx::Dress, false)
                .contains("Tap beside: back to the workshop")
        );
    }
}
