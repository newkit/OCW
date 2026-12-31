//! Touch steering in a ride for both apps (spec §3.2.3): Bevy's touches
//! (the browser's touch pointers through winit, the desktop's touch
//! screens on Windows / Linux) → the pure state machine
//! `ocw_client::input::touch::TouchSteer` → the ride's client (line or
//! lean), the junction fan's exit (a tap on its arrow), the chase camera
//! (two fingers: drag orbits, pinch sets the distance), and the on-screen
//! controls of spec 3.2.3 *The on-screen controls*:
//!
//! - the **menu button** (☰, top left): a tap opens the menu, as Esc /
//!   gamepad Start, and closes it again;
//! - the **hide button** (the eye beside it): hides / shows the chevrons,
//!   the zone marks and the tips (`controls.touch_controls`, saved) –
//!   hidden controls are not drawn, every touch area still works; the
//!   first time a note says so;
//! - the **faster / slower zones** (they replaced the + / − / stop
//!   buttons): the top quarter of the screen is ↑, the bottom quarter
//!   takes power away, while the power is the virtual trainer's
//!   (`ocw_client::input::power_zones`; [`TouchPower`], read by both
//!   apps' power keys). Steering keeps the half between them.
//!
//! - **haptics** (spec 3.2.3 *Haptics*, TS6): a [`HapticPulse`] message
//!   of 10 ms on a tap step (steering, faster / slower, an exit tapped on
//!   the fan) and 20 ms when the junction's choice locks
//!   (`ocw_client::input::haptics`; `controls.haptics`). The browser
//!   plays it with `navigator.vibrate`, the desktop ignores it.
//!
//! The hints' presence (`TouchPresence`) follows the last input device;
//! everything is drawn by `ocw_render::touch_hud` from [`TouchHud`].
//!
//! Steering and the zones are active only in the ride's input context
//! (not while the menu, the console or the workshop is open), not in
//! flight (unicorn mode has its own touch, `crate::god::touch`) and not
//! with `controls.touch_steer off`; the zones also not while the page
//! shows a panel or a text field over the ride ([`TouchBlocked`]). A
//! finger already down when the zones become active counts only after it
//! was lifted.

use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::input::touch::Touches;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use ocw_client::input::ThrottleKeys;
use ocw_client::input::haptics::{Cues, Haptics};
use ocw_client::input::power_zones::{PowerDir, PowerTouch, PowerZones};
use ocw_client::input::touch::{
    Fan, Insets, Pos, Rect, Side, TouchEvent, TouchFrame, TouchPresence, TouchSetting, TouchSteer,
    TouchZones, ZoneHeight,
};
use ocw_render::RideView;
use ocw_render::camera::CameraOrbit;
use ocw_render::menu::InputContext;
use ocw_render::safe_area::SafeArea;
use ocw_render::touch_hud::{CornerButton, PowerEdge, TouchHud, page_row_with_location};

use crate::settings::UserSettings;

pub struct TouchSteerPlugin;

impl Plugin for TouchSteerPlugin {
    fn build(&self, app: &mut App) {
        crate::configure_sets(app);
        app.init_resource::<RideTouch>()
            .init_resource::<TouchHud>()
            .init_resource::<TouchPower>()
            .init_resource::<TouchBlocked>()
            .init_resource::<ConsoleButton>()
            .init_resource::<CameraOrbit>()
            .init_resource::<ocw_render::camera::CameraInput>()
            .add_message::<HapticPulse>()
            .add_systems(Update, touch_steer.after(crate::RideViewSet));
        crate::dev_junction::plugin(app);
    }
}

/// How long a tap's chevron flashes (s).
pub const FLASH_S: f64 = 0.15;
/// How long a faster / slower step's feedback shows (s).
pub const POWER_FLASH_S: f64 = 0.9;
/// How long the note of the hide button shows (s).
pub const TOAST_S: f64 = 4.0;
/// The first-ride tip; with the faster / slower zones on (the power is
/// the virtual trainer's) the short one that names them too – it must
/// stay above the rider on a small phone.
pub const TIP: &str =
    "Tap or hold the left / right side to steer \u{2013} two fingers move the camera";
pub const TIP_POWER: &str =
    "Sides: steer \u{2013} top: faster \u{2013} bottom: slower \u{2013} two fingers: camera";
/// The note when the controls are hidden the first time.
pub const HIDDEN_NOTE: &str = "Controls hidden \u{2013} they still work";

/// A short vibration for a touch moment (spec 3.2.3 *Haptics*): written
/// by the touch system, played by the browser app (`navigator.vibrate`
/// where it exists); the desktop app has no API and ignores it.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HapticPulse {
    pub ms: u32,
}

/// The page shows something over the ride that takes the touches or the
/// rider's attention (the browser's page log, its Devices panel, a text
/// field with the on-screen keyboard): the faster / slower zones are off
/// meanwhile. Set by the app.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TouchBlocked(pub bool);

/// The console button (third in the top-left row, right of the eye): the
/// browser app's page log panel (`window.ocwLog`, spec 14 Phase 10, 10G
/// *The console button*). The desktop never sets [`Self::available`], so
/// it has no such button. The browser app keeps `open` in step with the
/// panel and carries out `request` (a tap since its last look).
#[derive(Resource, Debug, Default, Clone, PartialEq, Eq)]
pub struct ConsoleButton {
    /// The app has a log panel to open (the browser app).
    pub available: bool,
    /// The panel is open now (the app writes it).
    pub open: bool,
    /// A tap asks the app to toggle the panel (the app clears it).
    pub request: bool,
    /// The taps so far (tests, `touch` state).
    pub taps: u32,
    /// The page has a *Devices* button for the row's next slot (HTML: the
    /// browser's Bluetooth chooser wants a click on the page). Its touches
    /// never reach the app; one that lands in the slot all the same does
    /// not steer.
    pub devices: bool,
    /// The page has a *Where I am* button for the slot after it (HTML too:
    /// the browser gives the location only to a click on the page).
    pub here: bool,
}

/// The ride's touch state (shared by both apps).
#[derive(Resource, Default)]
pub struct RideTouch {
    pub steer: TouchSteer,
    presence: Option<TouchPresence>,
    flash: Option<(Side, f64)>,
    /// The last frame's result and whether the zones were active.
    pub last: TouchFrame,
    pub active: bool,
    pub shown: bool,
    /// The fingers that went down on the navi, and the taps on it so far
    /// (each its next screen, spec 3.2 H2).
    navi_fingers: Vec<u64>,
    pub navi_taps: u32,
    /// The last exit chosen by a tap on the fan (taken by the client) …
    pub last_exit: Option<usize>,
    /// … and the last exit arrow tapped.
    pub tapped_exit: Option<usize>,
    /// The faster / slower zones' finger.
    pub power_touch: PowerTouch,
    /// The zones were on in the last frame, and where the top zone ends
    /// and the bottom zone starts (window px, logical).
    pub power: bool,
    pub power_band: Option<(f32, f32)>,
    /// The last step's feedback: the edge, where across the window (px)
    /// and until when.
    power_flash: Option<(PowerEdge, f32, f64)>,
    /// The menu and hide buttons showed in the last frame (their taps
    /// count) …
    pub buttons: bool,
    /// … where they are (window px, logical) …
    pub buttons_at: Vec<(CornerButton, Rect)>,
    /// … and the fingers that went down on one.
    button_fingers: Vec<(u64, CornerButton)>,
    /// The hide button's note, until when.
    toast: Option<f64>,
    /// The menu button's taps so far (each opened or closed the menu).
    pub menu_taps: u32,
    /// The haptic pulses (spec 3.2.3 TS6): the lock seen, the counts.
    pub haptics: Haptics,
    /// A pinch over the navigation map: its wheel steps not yet a level.
    pub map_pinch: f64,
    /// Map zoom steps by pinches so far (the tests).
    pub map_pinches: u32,
}

/// A pinch over the navigation map steps its zoom one level per this many
/// wheel steps (the camera's: e^0.12 each – about a fifth wider or
/// narrower between the fingers).
pub const MAP_PINCH_STEP: f64 = 1.6;

/// The faster / slower zones' keys (spec 3.2.3): a tap at the top is ↑
/// pressed (25 W), held there ↑ held (the ramp); a tap at the bottom
/// takes 10 W (and stops once none is left), held there the power ramps
/// down. Taken by the app's power keys each frame ([`TouchPower::take`])
/// and fed with the keyboard's into the shared `KeyThrottle`.
#[derive(Resource, Debug, Default)]
pub struct TouchPower {
    /// Presses since the app last took them.
    pending: ThrottleKeys,
    /// The zone held now.
    pub held: Option<PowerDir>,
}

impl TouchPower {
    /// One step of `dir` (a tap, or the start of a hold at the top).
    pub fn step(&mut self, dir: PowerDir) {
        match dir {
            PowerDir::Faster => self.pending.up_pressed = true,
            PowerDir::Slower => self.pending.slower_pressed = true,
        }
    }

    /// A finger began to hold the bottom zone: a new press for the soft
    /// lock at 0 W (spec 3.2 *Soft lock at 0 W*), no step.
    pub fn hold_start(&mut self, dir: PowerDir) {
        if dir == PowerDir::Slower {
            self.pending.slower_hold_start = true;
        }
    }

    /// The keys of this frame: the steps since the last call, and the
    /// ramp of the zone a finger stays on.
    pub fn take(&mut self) -> ThrottleKeys {
        let mut k = std::mem::take(&mut self.pending);
        k.up_held |= self.held == Some(PowerDir::Faster);
        k.slower_held |= self.held == Some(PowerDir::Slower);
        k
    }
}

/// The menu and hide buttons' rectangles in window px (logical), from the
/// shared layout in UI px.
fn button_rects(
    ui_off: Vec2,
    ui_size: Vec2,
    ui_scale: f32,
    boxes: Option<&ocw_render::hud::HudBoxes>,
    left_handed: bool,
    page: &ConsoleButton,
) -> Vec<(CornerButton, Rect)> {
    let k = ui_scale.max(0.1);
    let avoid = boxes
        .map(|b| ocw_render::touch_hud::top_boxes(b, ui_off, k))
        .unwrap_or_default();
    let (console, devices, here) = (page.available, page.devices, page.here);
    page_row_with_location(ui_size / k, k, &avoid, left_handed, console, devices, here)
        .into_iter()
        .map(|(b, r)| {
            let (min, max) = (r.min * k + ui_off, r.max * k + ui_off);
            (b, Rect::new(min.x, min.y, max.x, max.y))
        })
        .collect()
}

/// The touch settings of this frame.
struct TouchSettings {
    /// `controls.touch`: touch mode for the menu (spec 3.2.2).
    mode: TouchSetting,
    steer: TouchSetting,
    zones: ZoneHeight,
    tip_seen: bool,
    /// `controls.touch_controls hidden`.
    hidden: bool,
    hidden_hint_seen: bool,
    /// `controls.touch_hand left`: the buttons at the top right.
    left_handed: bool,
    /// `controls.haptics` (on unless set off).
    haptics: bool,
}

fn touch_settings(world: &World) -> TouchSettings {
    let Some(s) = world.get_resource::<UserSettings>() else {
        return TouchSettings {
            mode: TouchSetting::Auto,
            steer: TouchSetting::Auto,
            zones: ZoneHeight::Full,
            tip_seen: false,
            hidden: false,
            hidden_hint_seen: false,
            left_handed: false,
            haptics: true,
        };
    };
    let word = |k| s.settings.get(k).map(|v| v.to_string()).unwrap_or_default();
    TouchSettings {
        mode: TouchSetting::parse(&word("controls.touch")),
        steer: TouchSetting::parse(&word("controls.touch_steer")),
        zones: ZoneHeight::parse(&word("controls.touch_zones")),
        tip_seen: word("controls.touch_tip_seen") == "on",
        hidden: word("controls.touch_controls") == "hidden",
        hidden_hint_seen: word("controls.touch_hidden_hint_seen") == "on",
        left_handed: word("controls.touch_hand") == "left",
        haptics: word("controls.haptics") != "off",
    }
}

/// Opens the menu, or closes it (the menu button; as Esc / Start).
fn toggle_menu(world: &mut World) {
    if let Some(mut m) = world.get_resource_mut::<crate::menu::MenuState>() {
        let action = if m.menu.is_open() {
            ocw_client::menu::model::Action::Close
        } else {
            ocw_client::menu::model::Action::Open
        };
        m.queue(action);
    }
}

/// The window's size (logical px) and the HUD's scale.
fn window(world: &mut World) -> (Vec2, f32) {
    let mut q = world.query_filtered::<&Window, With<PrimaryWindow>>();
    let size = q.single(world).map_or(Vec2::new(1280.0, 720.0), |w| {
        Vec2::new(w.width(), w.height())
    });
    let scale = world.get_resource::<UiScale>().map_or(1.0, |s| s.0);
    (size, scale)
}

fn pos(v: Vec2) -> Pos {
    Pos::new(v.x, v.y)
}

/// The frame's touch events from Bevy's [`Touches`].
fn touch_events(t: &Touches) -> Vec<TouchEvent> {
    let mut out: Vec<TouchEvent> = t
        .iter_just_pressed()
        .map(|f| TouchEvent::Start {
            id: f.id(),
            pos: pos(f.position()),
        })
        .collect();
    out.extend(t.iter().map(|f| TouchEvent::Move {
        id: f.id(),
        pos: pos(f.position()),
    }));
    out.extend(t.iter_just_released().map(|f| TouchEvent::End {
        id: f.id(),
        pos: pos(f.position()),
    }));
    out.extend(
        t.iter_just_canceled()
            .map(|f| TouchEvent::Cancel { id: f.id() }),
    );
    out
}

/// Whether another device than touch was used this frame (a key, a
/// click, a gamepad), and the mouse's move (px) – for the hints.
fn other_input(world: &mut World) -> (bool, bool, f32) {
    let key = world
        .get_resource::<ButtonInput<KeyCode>>()
        .is_some_and(|k| k.get_pressed().next().is_some() || k.get_just_pressed().next().is_some());
    let click = world
        .get_resource::<ButtonInput<MouseButton>>()
        .is_some_and(|b| b.get_just_pressed().next().is_some());
    let moved = world
        .get_resource::<AccumulatedMouseMotion>()
        .map_or(0.0, |m| m.delta.length());
    let mut q = world.query::<&Gamepad>();
    let pad = q.iter(world).any(|p| {
        p.get_just_pressed().next().is_some()
            || p.left_stick().length() > ocw_client::input::STICK_DEAD_ZONE * 2.0
            || p.right_stick().length() > ocw_client::input::STICK_DEAD_ZONE * 2.0
    });
    (key || pad, click, moved)
}

fn cursor(world: &mut World) -> Option<Pos> {
    let mut q = world.query_filtered::<&Window, With<PrimaryWindow>>();
    q.single(world).ok()?.cursor_position().map(pos)
}

/// One finger's way over the picture for the look-around view; whether the
/// view is on. A finger that began on something with a tap of its own is
/// not taken, and with a second one down nothing turns.
fn look_drag(
    world: &mut World,
    events: &[TouchEvent],
    taken: &[Rect],
    accepts_input: bool,
) -> bool {
    let Some(mut d) = world.get_resource_mut::<crate::look_around::LookDrag>() else {
        return false;
    };
    if !d.on {
        return false;
    }
    if !accepts_input {
        // A gesture in a menu belongs to the menu, even if the finger
        // stays on the screen after it closes.
        d.finger = None;
        d.moved = Vec2::ZERO;
        return true;
    }
    for e in events {
        match *e {
            TouchEvent::Start { id, pos } if d.finger.is_none() => {
                if !taken.iter().any(|r| r.contains(pos)) {
                    d.finger = Some((id, Vec2::new(pos.x, pos.y)));
                }
            }
            TouchEvent::Move { id, pos } => {
                if let Some((f, from)) = d.finger
                    && f == id
                {
                    let to = Vec2::new(pos.x, pos.y);
                    d.finger = Some((id, to));
                    d.moved += to - from;
                }
            }
            TouchEvent::End { id, .. } | TouchEvent::Cancel { id } => {
                if d.finger.is_some_and(|(f, _)| f == id) {
                    d.finger = None;
                }
            }
            TouchEvent::Start { .. } => {}
        }
    }
    let fingers = (events.iter())
        .filter(|e| matches!(e, TouchEvent::Move { .. }))
        .count();
    if fingers > 1 {
        d.moved = Vec2::ZERO;
    }
    true
}

/// The frame's touch steering (see the module docs).
pub(crate) fn touch_steer(world: &mut World) {
    let now = crate::now(world);
    let dt = world
        .get_resource::<Time>()
        .map_or(0.0, |t| t.delta_secs_f64());
    let TouchSettings {
        mode,
        steer: setting,
        zones: zone_height,
        tip_seen,
        mut hidden,
        hidden_hint_seen,
        left_handed,
        haptics,
    } = touch_settings(world);
    let (size, ui_scale) = window(world);
    let events = world
        .get_resource::<Touches>()
        .map(touch_events)
        .unwrap_or_default();
    let first_touch = events.iter().find_map(|e| match e {
        TouchEvent::Start { pos, .. } => Some(*pos),
        _ => None,
    });
    let (other, click, moved) = other_input(world);
    let cursor = cursor(world);
    let context = world.get_resource::<InputContext>().copied();
    let ride_input = context.is_none_or(|c| c == InputContext::Ride);
    let menu_open = context == Some(InputContext::Menu);
    let active = crate::riding(world)
        && ride_input
        && crate::god::not_flying(world)
        && setting != TouchSetting::Off;
    // The safe area (spec §3.2.3: notch, home bar; the page's
    // `env(safe-area-inset-*)`): the zones keep out of it, and the HUD –
    // the fan too – is laid out inside it.
    let safe = world
        .get_resource::<SafeArea>()
        .copied()
        .unwrap_or_default()
        .usable(size);
    let (ui_off, ui_size) = safe.inner(size);
    // The zones, without the junction fan (its arrows are tap targets).
    let mut zones = TouchZones::new(size.x, size.y);
    zones.zone_height = zone_height;
    zones.insets = Insets {
        top: safe.top,
        right: safe.right,
        bottom: safe.bottom,
        left: safe.left,
    };
    let view = world.get_resource::<RideView>();
    let junction = view.and_then(|v| v.junction.clone());
    let pin = view.is_some_and(|v| v.here.is_some());
    // Right of the elevation profile where it would cover it, as drawn
    // (`ocw_render::junction::fan_box`).
    let profile = world
        .get_resource::<ocw_render::hud::HudBoxes>()
        .and_then(|b| b.profile)
        .map(|[x, y, w, h]| {
            let min = Vec2::new(x, y) - ui_off;
            bevy::math::Rect::from_corners(min, min + Vec2::new(w, h))
        });
    let fan = junction.as_ref().map(|_| {
        let g = ocw_render::junction::fan_geometry_beside(ui_size, ui_scale, profile);
        let (min, max) = (g.min + ui_off, g.max + ui_off);
        Fan {
            rect: Rect::new(min.x, min.y, max.x, max.y),
            pivot: pos(g.pivot + ui_off),
            arrow_len: g.arrow_len,
        }
    });
    if let Some(f) = &fan {
        zones.excluded.push(f.rect);
    }
    // What would touch the fan is not drawn while it shows
    // (`ocw_render::junction_clear`), so it takes no tap either: the whole
    // fan is the arrows'.
    let off_the_fan = |r: &Rect| {
        fan.as_ref().is_none_or(|f| {
            r.max.x <= f.rect.min.x
                || r.min.x >= f.rect.max.x
                || r.max.y <= f.rect.min.y
                || r.min.y >= f.rect.max.y
        })
    };
    // The menu and hide buttons are tap targets, not steering: where
    // they were drawn in the last frame.
    let buttons_on = world.resource::<RideTouch>().buttons;
    let page_buttons = world.resource::<ConsoleButton>().clone();
    // (Below the HUD's boxes as they were before the menu opened, as the
    // renderer draws them: `ButtonAnchor`.)
    let boxes = match world.get_resource::<ocw_render::touch_hud::ButtonAnchor>() {
        Some(a) => a.0.clone(),
        None => world.get_resource::<ocw_render::hud::HudBoxes>().cloned(),
    };
    let mut buttons_at = if buttons_on {
        button_rects(
            ui_off,
            ui_size,
            ui_scale,
            boxes.as_ref(),
            left_handed,
            &page_buttons,
        )
    } else {
        Vec::new()
    };
    buttons_at.retain(|(_, r)| off_the_fan(r));
    zones.excluded.extend(buttons_at.iter().map(|(_, r)| *r));
    // The navi: a tap on it shows its next screen, never steers (spec 3.2
    // H2) – in the ride, not in flight (a finger there turns the unicorn).
    let navi = world
        .get_resource::<ocw_render::navi_map::NaviMapInfo>()
        // No room beside the junction picker: the slim bar. Hidden: its
        // tab (a tap shows screen 1 again).
        .and_then(|i| i.rect.or(i.bar.map(|b| b.screen)).or(i.tab))
        .filter(|_| ride_input && crate::riding(world) && crate::god::not_flying(world))
        .map(|[x, y, w, h]| Rect::new(x, y, x + w, y + h))
        .filter(off_the_fan);
    zones.excluded.extend(navi);
    // Looking around with the phone (spec 3.2.9): a finger on the
    // picture turns it; it neither steers nor changes the power. The fan,
    // the buttons and the navi keep their taps.
    let blocked = world.get_resource::<TouchBlocked>().is_some_and(|b| b.0);
    let looking = look_drag(world, &events, &zones.excluded, ride_input && !blocked);
    if looking {
        zones.excluded.push(Rect::new(0.0, 0.0, size.x, size.y));
    }
    // The faster / slower zones (the top and bottom quarter of the safe
    // area) while the power is the virtual trainer's and the page shows
    // nothing over the ride; steering keeps the half between them.
    let virtual_power = crate::client(world).is_some_and(|c| c.virtual_device());
    let power_zones = (active && virtual_power && !blocked && !looking).then(|| PowerZones {
        width: size.x,
        height: size.y,
        insets: zones.insets,
        excluded: zones.excluded.clone(),
    });
    if let Some(z) = &power_zones {
        zones.band = Some(z.band());
    }
    // The arms' drawn directions: the symbolic fan (spec 2.2.1).
    let angles: Vec<f64> = junction
        .as_ref()
        .map(|j| {
            ocw_render::junction::fan_slots(
                &j.exits.iter().map(|e| e.angle_deg).collect::<Vec<_>>(),
            )
        })
        .unwrap_or_default();
    // The state machine.
    let mut touch = std::mem::take(&mut *world.resource_mut::<RideTouch>());
    let presence = touch.presence.get_or_insert_with(|| {
        let facts = world
            .get_resource::<crate::quality::QualityContext>()
            .map(|q| q.device.touch_facts())
            .unwrap_or_default();
        TouchPresence::new(facts)
    });
    let mut power = std::mem::take(&mut *world.resource_mut::<TouchPower>());
    // The menu and hide buttons: a finger that goes down and lifts on
    // one. The menu button also over the open menu (it closes it).
    let mut pressed: Vec<CornerButton> = Vec::new();
    for e in &events {
        match *e {
            TouchEvent::Start { id, pos } if ride_input || menu_open => {
                if let Some((b, _)) = buttons_at.iter().find(|(_, r)| r.contains(pos))
                    && (ride_input || *b == CornerButton::Menu)
                {
                    touch.button_fingers.push((id, *b));
                }
            }
            TouchEvent::End { id, pos } => {
                if let Some(i) = touch.button_fingers.iter().position(|(f, _)| *f == id) {
                    let (_, b) = touch.button_fingers.remove(i);
                    if buttons_at.iter().any(|(k, r)| *k == b && r.contains(pos)) {
                        pressed.push(b);
                    }
                }
            }
            TouchEvent::Cancel { id } => {
                touch.button_fingers.retain(|(f, _)| *f != id);
            }
            _ => {}
        }
    }
    if !(ride_input || menu_open) {
        touch.button_fingers.clear();
    }
    let mut navi_tapped = false;
    for e in &events {
        match *e {
            TouchEvent::Start { id, pos } if navi.is_some_and(|r| r.contains(pos)) => {
                touch.navi_fingers.push(id);
            }
            TouchEvent::End { id, pos } if touch.navi_fingers.contains(&id) => {
                touch.navi_fingers.retain(|f| *f != id);
                navi_tapped |= navi.is_some_and(|r| r.contains(pos));
            }
            TouchEvent::Cancel { id } => touch.navi_fingers.retain(|f| *f != id),
            _ => {}
        }
    }
    if navi_tapped {
        touch.navi_taps += 1;
        crate::bindings::next_navi_screen(world);
    }
    for b in pressed {
        match b {
            CornerButton::Menu => {
                toggle_menu(world);
                touch.menu_taps += 1;
            }
            CornerButton::Console => {
                if let Some(mut c) = world.get_resource_mut::<ConsoleButton>() {
                    c.request = true;
                    c.taps += 1;
                }
            }
            // (Pressed on the page.)
            CornerButton::Devices | CornerButton::Here => {}
            CornerButton::Hide => {
                hidden = !hidden;
                let word = if hidden { "hidden" } else { "shown" };
                crate::settings::save_setting(world, "controls.touch_controls", word);
                // The first time: say that the touch areas still work.
                touch.toast = (hidden && !hidden_hint_seen).then_some(now + TOAST_S);
                if hidden && !hidden_hint_seen {
                    crate::settings::save_setting(world, "controls.touch_hidden_hint_seen", "on");
                }
                info!("touch controls {word}");
            }
        }
    }
    // The faster / slower zones.
    for e in &events {
        touch.power_touch.event(*e, now);
    }
    let power_frame = touch.power_touch.update(power_zones.as_ref(), now);
    // A tap is a step; a hold at the top starts with one (↑ pressed,
    // then held), a hold at the bottom only ramps down – it never stops.
    let hold_step = power_frame.hold_start.filter(|d| *d == PowerDir::Faster);
    for dir in [power_frame.tap, hold_step].into_iter().flatten() {
        power.step(dir);
    }
    // A hold at the bottom is a new press for the soft lock at 0 W (spec
    // 3.2 *Soft lock at 0 W*): at 0 W it brakes, at a standstill it
    // reverses.
    if let Some(dir) = power_frame.hold_start {
        power.hold_start(dir);
    }
    power.held = power_frame.held;
    let edge = |d: PowerDir| match d {
        PowerDir::Faster => PowerEdge::Top,
        PowerDir::Slower => PowerEdge::Bottom,
    };
    if let (Some(dir), Some(at)) = (power_frame.tap.or(power_frame.held), power_frame.at) {
        touch.power_flash = Some((edge(dir), at.x, now + POWER_FLASH_S));
    }
    for e in events {
        touch.steer.event(e, now);
    }
    let frame = if active {
        let fan_arg = fan.as_ref().map(|f| (f, angles.as_slice()));
        match crate::client_mut(world) {
            Some(mut client) => touch.steer.update(&zones, fan_arg, &mut *client, dt),
            None => TouchFrame::default(),
        }
    } else {
        touch.steer.suspend();
        TouchFrame::default()
    };
    touch.tapped_exit = frame.exit.or(touch.tapped_exit);
    let mut exit_chosen = false;
    if let Some(i) = frame.exit
        && !crate::dev_junction::choose(world, i)
        && let Some(mut client) = crate::client_mut(world)
        && let Some(said) = client.choose_exit(i)
    {
        info!("touch: {said}");
        touch.last_exit = Some(i);
        exit_chosen = true;
    }
    // A pinch that began over the navigation map zooms the map (one level
    // per [`MAP_PINCH_STEP`]; spread = closer), never the camera (the
    // user, 2026-12-01: "touch gestures: implement pinch and zoom").
    let map_rect = world
        .get_resource::<ocw_render::navi_map::NaviMapInfo>()
        .and_then(|m| m.rect.map(|r| (r, m.level)));
    let on_map = map_rect.filter(|([l, t, w, h], _)| {
        frame
            .pinch_at
            .is_some_and(|p| p.x >= *l && p.x <= l + w && p.y >= *t && p.y <= t + h)
    });
    if let Some((_, level)) = on_map {
        touch.map_pinch += frame.camera_zoom;
        if touch.map_pinch.abs() >= MAP_PINCH_STEP {
            let in_ = touch.map_pinch > 0.0;
            touch.map_pinch = 0.0;
            touch.map_pinches += 1;
            let now_mode = world
                .get_resource::<ocw_render::navi_map::MapZoom>()
                .map(|z| z.0)
                .unwrap_or_default();
            let next = now_mode.step(in_, level.saturating_sub(1));
            if let Some(mut c) = world.get_resource_mut::<ocw_render::console::ConsoleState>() {
                c.queue(format!("set display.map_zoom {}", next.label()));
            }
        }
    } else if frame.pinch_at.is_none() {
        touch.map_pinch = 0.0;
    }
    // (The ride's camera is not on the screen while looking around.)
    if !looking && on_map.is_none() && (frame.camera_drag != (0.0, 0.0) || frame.camera_zoom != 0.0)
    {
        world.resource_mut::<CameraOrbit>().apply(
            Vec2::new(frame.camera_drag.0, frame.camera_drag.1),
            frame.camera_zoom as f32,
        );
        // Camera input: *Reset camera view after* waits (spec 3.2.6).
        if let Some(mut input) = world.get_resource_mut::<ocw_render::camera::CameraInput>() {
            input.0.moved = true;
        }
    }
    // A two-finger double tap resets the camera (spec 3.2.6 Q4).
    if frame.camera_reset
        && !looking
        && let Some(mut input) = world.get_resource_mut::<ocw_render::camera::CameraInput>()
    {
        input.0.reset = true;
    }
    // The hints follow the last input device.
    if let Some(p) = first_touch {
        presence.touch(now, p);
    }
    if other {
        presence.key();
    }
    if click {
        presence.click(now, cursor);
    }
    if first_touch.is_none() && touch.steer.fingers() == 0 {
        presence.mouse_move(now, moved, cursor);
    }
    if let Some(side) = frame.tap {
        touch.flash = Some((side, now + FLASH_S));
    }
    let flash = touch
        .flash
        .filter(|(_, until)| now < *until)
        .map(|(s, _)| s);
    // Touch stays the HUD's form under the open menu (no key help comes
    // back, so the top panel and the menu button below it keep their
    // place); the hints themselves are not drawn there.
    let menu_over_ride = menu_open
        && crate::riding(world)
        && crate::god::not_flying(world)
        && setting != TouchSetting::Off;
    let shown = (active || menu_over_ride) && presence.shown(setting);
    // The menu and hide buttons: on a touch device (or after a touch),
    // in the ride – in flight and with the steering *off* too – and the
    // menu button over the open menu.
    let touch_device = presence.shown(if setting == TouchSetting::Off {
        TouchSetting::Auto
    } else {
        setting
    });
    let buttons = crate::riding(world) && (ride_input || menu_open) && touch_device;
    // Touch mode (spec 3.2.2, `controls.touch`): the menu's rows a finger
    // high – on a touch device or after a touch (also outside a ride),
    // off again after a key, a click or a mouse move.
    let menu_touch = presence.shown(mode);
    if let Some(mut t) = world.get_resource_mut::<ocw_render::menu::MenuTouch>() {
        t.set_if_neq(ocw_render::menu::MenuTouch(menu_touch));
    }
    // Haptics: the frame's touch moments (the lock only in a ride on a
    // touch device).
    let cues = Cues {
        tap_step: frame.tap.is_some(),
        power_step: power_frame.tap.is_some() || hold_step.is_some(),
        exit_chosen,
        junction_locked: junction.as_ref().map(|j| j.locked),
    };
    let felt = crate::riding(world) && touch_device;
    if let Some(p) = touch.haptics.frame(haptics, felt, cues) {
        world.write_message(HapticPulse { ms: p.ms });
    }
    let steered = frame.left_held || frame.right_held || frame.tap.is_some();
    if steered && !tip_seen {
        mark_tip_seen(world);
    }
    // The step's feedback: the power after it ("▲ 220 W"), or the stop.
    touch.power_flash = touch
        .power_flash
        .filter(|(_, _, until)| now < *until && power_zones.is_some());
    let power_flash = touch.power_flash.map(|(e, x, _)| {
        let c = crate::client(world);
        let text = if e == PowerEdge::Bottom && c.is_some_and(|c| c.braking()) {
            format!("{} stop", e.arrow())
        } else {
            format!("{} {:.0} W", e.arrow(), c.map_or(0.0, |c| c.power_w()))
        };
        (
            e,
            text,
            ((x - ui_off.x) / ui_size.x.max(1.0)).clamp(0.0, 1.0),
        )
    });
    touch.toast = touch.toast.filter(|until| now < *until && hidden);
    let share = |y: f32| ((y - ui_off.y) / ui_size.y.max(1.0)).clamp(0.0, 1.0);
    let power_band = power_zones.as_ref().map(|z| z.band());
    // Keep the first-ride hint for later if a location note or question
    // would cover its middle (in particular on a phone turned sideways).
    let show_tip = shown
        && !looking
        && !pin
        && !tip_seen
        && !steered
        && world
            .get_resource::<crate::here::HereIcon>()
            .is_none_or(|i| i.here.note().is_none() && i.here.question().is_none());
    let tip = if power_zones.is_some() {
        TIP_POWER
    } else {
        TIP
    };
    let hud = TouchHud {
        shown,
        no_keyboard: presence.no_keyboard(),
        hidden,
        dimmed: presence.dimmed(now) && setting != TouchSetting::On,
        left_held: frame.left_held && !frame.right_held,
        right_held: frame.right_held && !frame.left_held,
        flash_left: flash == Some(Side::Left),
        flash_right: flash == Some(Side::Right),
        tip: show_tip.then(|| tip.to_string()),
        // Shares of the HUD's (the safe area's) height.
        zone_top: share(zones.top()),
        zone_bottom: share(zones.bottom()),
        buttons,
        menu_open,
        console: {
            let c = world.resource::<ConsoleButton>();
            c.available.then_some(c.open)
        },
        devices: page_buttons.available && page_buttons.devices,
        here: page_buttons.available && page_buttons.here,
        looking,
        button_held: touch.button_fingers.last().map(|(_, b)| *b),
        power: power_band.map(|(a, b)| (share(a), share(b))),
        power_held: power.held.map(edge),
        power_flash,
        toast: touch.toast.map(|_| HIDDEN_NOTE.to_string()),
        left_handed,
    };
    touch.power = power_zones.is_some();
    touch.power_band = power_band;
    touch.buttons = buttons;
    touch.buttons_at = if buttons {
        button_rects(
            ui_off,
            ui_size,
            ui_scale,
            boxes.as_ref(),
            left_handed,
            &page_buttons,
        )
    } else {
        Vec::new()
    };
    *world.resource_mut::<TouchPower>() = power;
    {
        let mut h = world.resource_mut::<TouchHud>();
        if *h != hud {
            *h = hud;
        }
    }
    touch.last = frame;
    touch.active = active;
    touch.shown = shown;
    *world.resource_mut::<RideTouch>() = touch;
}

/// A text field of the menu is being typed into (any of them: the place
/// search, Ride → Join's fields, the GPX name, the ANT+ network key, the
/// sign-in code; [`crate::text_entry`]): on a touch device the browser's
/// page shows a text bar that raises the on-screen keyboard and sends its
/// keys here. (The place search was missing here, so a phone never got
/// its keyboard on *Where to ride*.)
pub fn typing(world: &World) -> bool {
    crate::text_entry::typing(world)
}

/// The tip is shown once per device: the first touch steer ends it.
fn mark_tip_seen(world: &mut World) {
    crate::settings::save_setting(world, "controls.touch_tip_seen", "on");
}

/// The touch state as JSON for the browser test (`window.ocw.steer()`):
/// the line, the lean, autodrive, the zones and the hints.
pub fn state_json(world: &World) -> String {
    let c = crate::client(world);
    let t = world.get_resource::<RideTouch>();
    let hud = world.get_resource::<TouchHud>();
    let TouchSettings {
        steer: setting,
        zones,
        tip_seen,
        hidden,
        left_handed,
        haptics,
        ..
    } = touch_settings(world);
    let rect = |r: &Rect| {
        format!(
            "[{:.1}, {:.1}, {:.1}, {:.1}]",
            r.min.x, r.min.y, r.max.x, r.max.y
        )
    };
    serde_json_lite(&[
        ("riding", c.is_some().to_string()),
        // A text field of the menu is typed into (the page offers its
        // on-screen keyboard bar on a touch device).
        ("typing", typing(world).to_string()),
        // The field's label and kind (the text bar's placeholder and the
        // phone keyboard's layout), and whether the on-screen arrows show
        // instead (then no bar).
        (
            "typing_label",
            crate::text_entry::active(world).map_or("null".into(), |a| format!("{:?}", a.label)),
        ),
        (
            "typing_kind",
            crate::text_entry::active(world)
                .map_or("null".into(), |a| format!("\"{}\"", a.kind.as_str())),
        ),
        (
            "touch_arrows",
            world
                .get_resource::<crate::text_entry::TextEntry>()
                .is_some_and(|e| e.touch_arrows)
                .to_string(),
        ),
        (
            "line_m",
            c.and_then(|c| c.line_target())
                .map_or("null".into(), |v| format!("{v:.4}")),
        ),
        (
            "lean_rad",
            c.and_then(|c| c.lean())
                .map_or("null".into(), |v| format!("{v:.4}")),
        ),
        ("autodrive", c.is_some_and(|c| c.autodrive()).to_string()),
        ("active", t.is_some_and(|t| t.active).to_string()),
        ("shown", t.is_some_and(|t| t.shown).to_string()),
        ("fingers", t.map_or(0, |t| t.steer.fingers()).to_string()),
        ("left_held", t.is_some_and(|t| t.last.left_held).to_string()),
        (
            "right_held",
            t.is_some_and(|t| t.last.right_held).to_string(),
        ),
        (
            "last_exit",
            t.and_then(|t| t.last_exit)
                .map_or("null".into(), |i| i.to_string()),
        ),
        ("tip", hud.is_some_and(|h| h.tip.is_some()).to_string()),
        ("tip_seen", tip_seen.to_string()),
        (
            "setting",
            format!(
                "\"{}\"",
                match setting {
                    TouchSetting::Auto => "auto",
                    TouchSetting::On => "on",
                    TouchSetting::Off => "off",
                }
            ),
        ),
        (
            "zones",
            format!(
                "\"{}\"",
                match zones {
                    ZoneHeight::Full => "full",
                    ZoneHeight::Lower => "lower",
                }
            ),
        ),
        // The faster / slower zones (the top / bottom of the screen; no
        // power buttons since v7.18): on, where the top zone ends and
        // the bottom zone starts (logical px from the top), the zone
        // held, the feedback's text.
        ("power", t.is_some_and(|t| t.power).to_string()),
        (
            "power_zones",
            t.and_then(|t| t.power_band)
                .map_or("null".into(), |(a, b)| format!("[{a:.1}, {b:.1}]")),
        ),
        (
            "power_held",
            hud.and_then(|h| h.power_held).map_or("null".into(), |e| {
                match e {
                    PowerEdge::Top => "\"faster\"",
                    PowerEdge::Bottom => "\"slower\"",
                }
                .into()
            }),
        ),
        (
            "power_flash",
            hud.and_then(|h| h.power_flash.as_ref())
                .map_or("null".into(), |(_, text, _)| format!("\"{text}\"")),
        ),
        ("power_buttons", "[]".into()),
        ("braking", c.is_some_and(|c| c.braking()).to_string()),
        (
            "power_w",
            c.map_or("null".into(), |c| format!("{:.1}", c.power_w())),
        ),
        // The menu and hide buttons ([x0, y0, x1, y1], logical px: ☰,
        // then the eye), whether the controls are hidden, the note, the
        // menu button's taps.
        ("buttons", t.is_some_and(|t| t.buttons).to_string()),
        (
            "menu_button",
            t.and_then(|t| t.buttons_at.first())
                .map_or("null".into(), |(_, r)| rect(r)),
        ),
        (
            "hide_button",
            t.and_then(|t| t.buttons_at.get(1))
                .map_or("null".into(), |(_, r)| rect(r)),
        ),
        (
            "console_button",
            t.and_then(|t| {
                t.buttons_at
                    .iter()
                    .find(|(b, _)| *b == CornerButton::Console)
            })
            .map_or("null".into(), |(_, r)| rect(r)),
        ),
        ("controls_hidden", hidden.to_string()),
        // `controls.touch_hand`: "left" puts the buttons at the top right.
        (
            "hand",
            if left_handed { "\"left\"" } else { "\"right\"" }.to_string(),
        ),
        ("hints_drawn", hud.is_some_and(|h| h.hints()).to_string()),
        // Touch mode of the menu (spec 3.2.2) and the room it measured.
        (
            "menu_touch",
            world
                .get_resource::<ocw_render::menu::MenuTouch>()
                .is_some_and(|t| t.0)
                .to_string(),
        ),
        (
            "menu_room",
            world
                .get_resource::<ocw_render::menu::MenuFit>()
                .and_then(|f| f.room)
                .map_or_else(|| "null".to_string(), |r| r.to_string()),
        ),
        (
            "toast",
            hud.and_then(|h| h.toast.as_ref())
                .map_or("null".into(), |t| format!("\"{t}\"")),
        ),
        ("menu_taps", t.map_or(0, |t| t.menu_taps).to_string()),
        // Pinch (the user, 2026-12-01): the chase camera's distance (m)
        // and the map's zoom steps by pinches.
        (
            "camera_distance",
            world
                .get_resource::<CameraOrbit>()
                .map_or("null".into(), |o| format!("{:.3}", o.distance)),
        ),
        ("map_pinches", t.map_or(0, |t| t.map_pinches).to_string()),
        (
            "map_level",
            world
                .get_resource::<ocw_render::navi_map::NaviMapInfo>()
                .map_or("null".into(), |m| m.level.to_string()),
        ),
        // Haptics (spec 3.2.3 TS6): the setting, the pulses so far and
        // the last one's length (ms), whether the page can vibrate or not.
        ("haptics", haptics.to_string()),
        (
            "haptic_pulses",
            t.map_or(0, |t| t.haptics.pulses).to_string(),
        ),
        (
            "haptic_last_ms",
            t.map_or(0, |t| t.haptics.last_ms).to_string(),
        ),
        (
            "key_power_w",
            c.map_or("null".into(), |c| format!("{:.1}", c.key_power_w())),
        ),
        // The safe-area insets the zones and the HUD keep clear of
        // (top, right, bottom, left; logical px).
        ("insets", {
            let i = world
                .get_resource::<SafeArea>()
                .copied()
                .unwrap_or_default();
            format!("[{}, {}, {}, {}]", i.top, i.right, i.bottom, i.left)
        }),
    ])
}

/// A flat JSON object from already-encoded values.
fn serde_json_lite(fields: &[(&str, String)]) -> String {
    let body: Vec<String> = fields
        .iter()
        .map(|(k, v)| format!("\"{k}\": {v}"))
        .collect();
    format!("{{{}}}", body.join(", "))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::input::touch::{TouchInput, TouchPhase};
    use bevy::time::TimeUpdateStrategy;
    use ocw_client::client::ClientCore;
    use ocw_client::input::touch::{TAP_LEAN_STEP_RAD, TAP_LINE_STEP_M};
    use ocw_render::console::ConsoleCorePlugin;
    use ocw_server::local::FrameServer;
    use ocw_world::Route;

    use super::*;

    #[derive(Resource)]
    struct Ride {
        client: ClientCore,
        server: FrameServer,
    }

    fn step_ride(time: Res<Time>, mut ride: ResMut<Ride>) {
        let now = time.elapsed_secs_f64();
        let Ride { client, server } = &mut *ride;
        server.advance(time.delta_secs_f64());
        for m in server.drain() {
            let _ = client.on_server_message(&m, now);
        }
        client.predict_step();
    }

    /// A ride on the in-memory server with the shared touch steering, at
    /// 50 frames a second.
    fn app() -> App {
        app_with(|_| {})
    }

    /// [`app`] with more in it from the start.
    fn app_with(more: impl FnOnce(&mut App)) -> App {
        let route = Route::test_loop();
        let core = ClientCore::new(route.clone(), "Ada Rider", Default::default());
        let mut server = FrameServer::new(route.clone(), 0, 0.0);
        server.send(&core.hello());
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                20,
            )))
            .insert_resource(RideView::new(route))
            .insert_resource(Ride {
                client: core,
                server,
            })
            .insert_resource(crate::RideAccess {
                client: |w| w.get_resource::<Ride>().map(|r| &r.client),
                client_mut: |w| {
                    w.get_resource_mut::<Ride>()
                        .map(|r| r.map_unchanged(|r| &mut r.client))
                },
                send: |w, bytes| {
                    if let Some(mut r) = w.get_resource_mut::<Ride>() {
                        r.server.send(&bytes);
                    }
                },
            })
            .add_systems(Update, step_ride.in_set(crate::RideViewSet))
            .add_plugins((crate::settings::SettingsPlugin, TouchSteerPlugin));
        more(&mut app);
        for _ in 0..200 {
            app.update();
            if client(&app).rider_id().is_some() {
                break;
            }
        }
        assert!(client(&app).rider_id().is_some(), "joined");
        app.world_mut().resource_mut::<Ride>().client.steer_to(0.0);
        app
    }

    fn client(app: &App) -> &ClientCore {
        &app.world().resource::<Ride>().client
    }

    fn touch(app: &mut App, id: u64, phase: TouchPhase, x: f32, y: f32) {
        let window = Entity::PLACEHOLDER;
        app.world_mut().write_message(TouchInput {
            phase,
            position: Vec2::new(x, y),
            window,
            force: None,
            id,
        });
    }

    /// Holds a finger at (x, y) for `frames` frames (20 ms each).
    fn hold(app: &mut App, id: u64, x: f32, y: f32, frames: usize) {
        touch(app, id, TouchPhase::Started, x, y);
        for _ in 0..frames {
            app.update();
        }
        touch(app, id, TouchPhase::Ended, x, y);
        app.update();
    }

    fn line(app: &App) -> f64 {
        client(app).line_target().unwrap_or(0.0)
    }

    #[test]
    fn a_tap_and_a_hold_steer_the_line_in_autodrive() {
        let mut app = app();
        assert!(client(&app).autodrive());
        let l0 = line(&app);
        // A tap on the right half (one frame): +0.5 m.
        hold(&mut app, 1, 1000.0, 500.0, 1);
        assert!(
            (line(&app) - l0 - TAP_LINE_STEP_M).abs() < 1e-6,
            "{}",
            line(&app)
        );
        assert!(client(&app).autodrive(), "a touch never ends autodrive");
        // Held for 0.5 s on the left: 2 m/s × 0.5 s back (as the key).
        let l1 = line(&app);
        hold(&mut app, 2, 200.0, 500.0, 25);
        assert!((l1 - line(&app) - 1.0).abs() < 1e-6, "{}", line(&app));
        // The hints showed after the touch (the desktop: no facts).
        assert!(
            app.world()
                .resource::<RideTouch>()
                .presence
                .unwrap()
                .shown(TouchSetting::Auto)
        );
        let json = state_json(app.world());
        assert!(json.contains("\"autodrive\": true"), "{json}");
        assert!(json.contains("\"tip_seen\": true"), "{json}");
    }

    /// Looking around with the phone (spec 3.2.9): a finger turns the
    /// picture and neither steers nor changes the power nor moves the
    /// ride's camera; one that begins on the navi or a button does not.
    #[test]
    fn a_finger_turns_the_look_around_view_and_does_not_steer() {
        let mut app = app_with(|app| {
            app.insert_resource(crate::look_around::LookDrag {
                on: true,
                ..Default::default()
            });
        });
        app.world_mut()
            .resource_mut::<Ride>()
            .client
            .set_virtual_device(true);
        app.update();
        let (l0, orbit) = (line(&app), *app.world().resource::<CameraOrbit>());
        let moved = |app: &App| app.world().resource::<crate::look_around::LookDrag>().moved;
        touch(&mut app, 1, TouchPhase::Started, 1000.0, 650.0);
        app.update();
        touch(&mut app, 1, TouchPhase::Moved, 900.0, 640.0);
        app.update();
        assert_eq!(moved(&app), Vec2::new(-100.0, -10.0));
        let hud = app.world().resource::<TouchHud>();
        assert!(hud.buttons, "the menu stays available");
        assert!(!hud.hints() && hud.tip.is_none() && hud.power.is_none());
        // A second finger: nothing turns, and the ride's camera stays.
        touch(&mut app, 2, TouchPhase::Started, 300.0, 400.0);
        app.update();
        touch(&mut app, 2, TouchPhase::Moved, 500.0, 400.0);
        touch(&mut app, 1, TouchPhase::Moved, 700.0, 640.0);
        app.update();
        assert_eq!(moved(&app), Vec2::ZERO);
        touch(&mut app, 1, TouchPhase::Ended, 700.0, 640.0);
        touch(&mut app, 2, TouchPhase::Ended, 500.0, 400.0);
        app.update();
        hold(&mut app, 3, 1000.0, 500.0, 1);
        assert_eq!(line(&app), l0);
        assert_eq!(*app.world().resource::<CameraOrbit>(), orbit);
        assert_eq!(take(&mut app), ThrottleKeys::default());
        // The view off: the same tap steers again.
        app.world_mut()
            .resource_mut::<crate::look_around::LookDrag>()
            .on = false;
        app.update();
        hold(&mut app, 4, 1000.0, 400.0, 1);
        assert!((line(&app) - l0 - TAP_LINE_STEP_M).abs() < 1e-6);
    }

    #[test]
    fn a_menu_or_page_panel_ends_a_finger_correction() {
        for menu in [true, false] {
            let mut app = app_with(|app| {
                app.insert_resource(crate::look_around::LookDrag {
                    on: true,
                    ..Default::default()
                });
            });
            touch(&mut app, 1, TouchPhase::Started, 500.0, 400.0);
            app.update();
            assert!(
                app.world()
                    .resource::<crate::look_around::LookDrag>()
                    .finger
                    .is_some()
            );
            if menu {
                app.insert_resource(InputContext::Menu);
            } else {
                app.insert_resource(TouchBlocked(true));
            }
            touch(&mut app, 1, TouchPhase::Moved, 450.0, 350.0);
            app.update();
            app.insert_resource(InputContext::Ride);
            app.insert_resource(TouchBlocked(false));
            touch(&mut app, 1, TouchPhase::Moved, 300.0, 350.0);
            app.update();
            let drag = app.world().resource::<crate::look_around::LookDrag>();
            assert!(drag.finger.is_none());
            assert_eq!(drag.moved, Vec2::ZERO);
        }
    }

    #[test]
    fn the_safe_area_keeps_the_zones_off_the_notch() {
        let mut app = app();
        // A notch on the left and a home bar (logical px), as the page
        // passes them.
        app.insert_resource(SafeArea {
            top: 0.0,
            right: 59.0,
            bottom: 21.0,
            left: 59.0,
        });
        let l0 = line(&app);
        // Behind the notch and on the home bar: nothing.
        hold(&mut app, 1, 40.0, 500.0, 1);
        hold(&mut app, 2, 1240.0, 500.0, 1);
        hold(&mut app, 3, 200.0, 710.0, 1);
        assert_eq!(line(&app), l0);
        // Inside the safe area each half steers.
        hold(&mut app, 4, 1000.0, 500.0, 1);
        assert!((line(&app) - l0 - TAP_LINE_STEP_M).abs() < 1e-6);
        hold(&mut app, 5, 200.0, 500.0, 1);
        assert!((line(&app) - l0).abs() < 1e-6);
        let json = state_json(app.world());
        assert!(json.contains("\"insets\": [0, 59, 21, 59]"), "{json}");
    }

    fn take(app: &mut App) -> ThrottleKeys {
        app.world_mut().resource_mut::<TouchPower>().take()
    }

    /// A ride on the virtual trainer with the hints on (a phone).
    fn virtual_app() -> App {
        let mut app = app();
        crate::settings::save_setting(app.world_mut(), "controls.touch_steer", "on");
        app.world_mut()
            .resource_mut::<Ride>()
            .client
            .set_virtual_device(true);
        app.update();
        app
    }

    /// The faster / slower zones (they replaced the + / − / stop
    /// buttons): on while the power is the virtual trainer's; a tap in
    /// the top quarter is ↑ pressed when it lifts, held there ↑ pressed
    /// and held (the ramp); a tap in the bottom quarter is one step
    /// slower, held there the ramp down – none of them steers, and the
    /// half between still steers.
    #[test]
    fn the_top_of_the_screen_is_faster_and_the_bottom_slower() {
        let mut app = app();
        crate::settings::save_setting(app.world_mut(), "controls.touch_steer", "on");
        app.update();
        assert!(app.world().resource::<TouchHud>().shown);
        assert_eq!(
            app.world().resource::<TouchHud>().power,
            None,
            "not with a power device"
        );
        // With a power device the halves take the height: the bottom
        // steers, the top band does nothing.
        let l0 = line(&app);
        hold(&mut app, 1, 1000.0, 650.0, 1);
        assert!((line(&app) - l0 - TAP_LINE_STEP_M).abs() < 1e-6);
        hold(&mut app, 2, 200.0, 650.0, 1);
        hold(&mut app, 3, 640.0, 60.0, 1);
        assert_eq!(take(&mut app), ThrottleKeys::default());
        app.world_mut()
            .resource_mut::<Ride>()
            .client
            .set_virtual_device(true);
        app.update();
        // 1280 × 720: the top zone ends at 180, the bottom starts at 540.
        assert_eq!(app.world().resource::<TouchHud>().power, Some((0.25, 0.75)));
        assert_eq!(
            app.world().resource::<RideTouch>().power_band,
            Some((180.0, 540.0))
        );
        let l0 = line(&app);
        take(&mut app);
        // A tap at the top: one step, when the finger lifts.
        touch(&mut app, 1, TouchPhase::Started, 900.0, 100.0);
        app.update();
        assert_eq!(take(&mut app), ThrottleKeys::default(), "not on touch-down");
        touch(&mut app, 1, TouchPhase::Ended, 900.0, 100.0);
        app.update();
        let k = take(&mut app);
        assert!(k.up_pressed && !k.up_held && !k.slower_pressed, "{k:?}");
        // The feedback: at the top edge, with the power.
        let hud = app.world().resource::<TouchHud>().clone();
        let (edge, text, x) = hud.power_flash.expect("the feedback");
        assert_eq!(edge, PowerEdge::Top);
        assert!(
            text.starts_with('\u{25b2}') && text.ends_with(" W"),
            "{text}"
        );
        assert!((x - 900.0 / 1280.0).abs() < 1e-3);
        // It fades.
        for _ in 0..60 {
            app.update();
        }
        assert_eq!(app.world().resource::<TouchHud>().power_flash, None);
        // Held at the top (20 ms frames): after 250 ms ↑ pressed once,
        // then held – the ramp – until the finger lifts.
        take(&mut app);
        touch(&mut app, 2, TouchPhase::Started, 300.0, 100.0);
        for _ in 0..10 {
            app.update();
        }
        assert_eq!(take(&mut app), ThrottleKeys::default(), "not yet a hold");
        for _ in 0..5 {
            app.update();
        }
        let k = take(&mut app);
        assert!(k.up_pressed && k.up_held, "{k:?}");
        assert_eq!(
            app.world().resource::<TouchHud>().power_held,
            Some(PowerEdge::Top)
        );
        app.update();
        let k = take(&mut app);
        assert!(!k.up_pressed && k.up_held, "held: the ramp, {k:?}");
        touch(&mut app, 2, TouchPhase::Ended, 300.0, 100.0);
        app.update();
        assert_eq!(take(&mut app), ThrottleKeys::default());
        assert_eq!(app.world().resource::<TouchHud>().power_held, None);
        // A tap at the bottom: one step slower; held: the ramp down.
        hold(&mut app, 3, 640.0, 650.0, 2);
        let k = take(&mut app);
        assert!(k.slower_pressed && !k.slower_held && !k.up_pressed, "{k:?}");
        let (edge, text, _) = app
            .world()
            .resource::<TouchHud>()
            .power_flash
            .clone()
            .expect("the feedback");
        assert_eq!(edge, PowerEdge::Bottom);
        assert!(text.starts_with('\u{25bc}'), "{text}");
        touch(&mut app, 4, TouchPhase::Started, 640.0, 650.0);
        for _ in 0..15 {
            app.update();
        }
        let k = take(&mut app);
        assert!(
            k.slower_held && k.slower_hold_start && !k.slower_pressed && !k.down_pressed,
            "{k:?}"
        );
        touch(&mut app, 4, TouchPhase::Ended, 640.0, 650.0);
        app.update();
        take(&mut app);
        assert_eq!(line(&app), l0, "no zone steered");
        // The half between still steers (and changes no power).
        hold(&mut app, 5, 1000.0, 400.0, 1);
        assert!((line(&app) - l0 - TAP_LINE_STEP_M).abs() < 1e-6);
        hold(&mut app, 6, 200.0, 400.0, 1);
        assert_eq!(take(&mut app), ThrottleKeys::default());
        // … but no longer above or below it.
        hold(&mut app, 7, 1000.0, 600.0, 1);
        assert!(
            (line(&app) - l0).abs() < 1e-6,
            "the bottom zone is not steering"
        );
        take(&mut app);
        let json = state_json(app.world());
        assert!(json.contains("\"power\": true"), "{json}");
        assert!(json.contains("\"power_zones\": [180.0, 540.0]"), "{json}");
        assert!(json.contains("\"power_buttons\": []"), "{json}");
    }

    /// The zones never fire by accident: not for a drag or a pinch, not
    /// in the safe-area insets, not while the menu is open or the page
    /// shows a panel or a text field, not with the steering *off*.
    #[test]
    fn the_zones_ignore_gestures_insets_the_menu_and_page_panels() {
        let mut app = virtual_app();
        take(&mut app);
        // A drag across the top (a scroll attempt).
        touch(&mut app, 1, TouchPhase::Started, 600.0, 100.0);
        app.update();
        touch(&mut app, 1, TouchPhase::Moved, 660.0, 100.0);
        for _ in 0..20 {
            app.update();
        }
        touch(&mut app, 1, TouchPhase::Ended, 660.0, 100.0);
        app.update();
        // A pinch with one finger in each zone, and the two-finger camera.
        let o0 = *app.world().resource::<CameraOrbit>();
        touch(&mut app, 2, TouchPhase::Started, 400.0, 100.0);
        touch(&mut app, 3, TouchPhase::Started, 800.0, 650.0);
        app.update();
        touch(&mut app, 2, TouchPhase::Moved, 440.0, 100.0);
        touch(&mut app, 3, TouchPhase::Moved, 840.0, 650.0);
        for _ in 0..20 {
            app.update();
        }
        assert!(
            app.world().resource::<CameraOrbit>().yaw != o0.yaw,
            "two fingers still move the camera"
        );
        touch(&mut app, 2, TouchPhase::Ended, 440.0, 100.0);
        touch(&mut app, 3, TouchPhase::Ended, 840.0, 650.0);
        app.update();
        assert_eq!(take(&mut app), ThrottleKeys::default(), "gestures: no step");
        // The notch and the home bar (a phone in portrait would have
        // them at the top and bottom: here 59 / 34 px).
        app.insert_resource(SafeArea {
            top: 59.0,
            right: 0.0,
            bottom: 34.0,
            left: 0.0,
        });
        app.update();
        hold(&mut app, 4, 640.0, 40.0, 1);
        hold(&mut app, 5, 640.0, 700.0, 1);
        assert_eq!(take(&mut app), ThrottleKeys::default(), "the insets");
        hold(&mut app, 6, 640.0, 80.0, 1);
        assert!(take(&mut app).up_pressed, "inside the safe area");
        app.insert_resource(SafeArea::default());
        // The page shows its log panel / a text field: the zones are off
        // (steering stays).
        app.insert_resource(TouchBlocked(true));
        app.update();
        assert_eq!(app.world().resource::<TouchHud>().power, None);
        let l0 = line(&app);
        hold(&mut app, 7, 640.0, 100.0, 1);
        hold(&mut app, 8, 1000.0, 650.0, 1);
        assert_eq!(take(&mut app), ThrottleKeys::default(), "blocked");
        assert!((line(&app) - l0 - TAP_LINE_STEP_M).abs() < 1e-6);
        app.insert_resource(TouchBlocked(false));
        // The menu is open: nothing, and a finger from then is ignored.
        app.insert_resource(InputContext::Menu);
        touch(&mut app, 9, TouchPhase::Started, 640.0, 100.0);
        app.update();
        app.insert_resource(InputContext::Ride);
        app.update();
        touch(&mut app, 9, TouchPhase::Ended, 640.0, 100.0);
        app.update();
        assert_eq!(take(&mut app), ThrottleKeys::default(), "the menu");
        // The steering off: no zones.
        crate::settings::save_setting(app.world_mut(), "controls.touch_steer", "off");
        app.update();
        hold(&mut app, 10, 640.0, 100.0, 1);
        assert_eq!(take(&mut app), ThrottleKeys::default(), "off");
    }

    fn button(app: &App, b: CornerButton) -> (f32, f32) {
        let t = app.world().resource::<RideTouch>();
        let (_, r) = t
            .buttons_at
            .iter()
            .find(|(k, _)| *k == b)
            .expect("the button shows");
        ((r.min.x + r.max.x) / 2.0, (r.min.y + r.max.y) / 2.0)
    }

    /// The console button (the browser app's page log): only where the app
    /// offers it; third in the row (right of the eye, mirrored for the left
    /// hand), 44 px or more; a tap asks the app to toggle the panel, never
    /// steers or changes the power; the HUD says whether the panel is open.
    #[test]
    fn the_console_button_asks_the_app_and_never_steers() {
        let mut app = virtual_app();
        assert!(app.world().resource::<TouchHud>().console.is_none());
        assert!(
            !app.world()
                .resource::<RideTouch>()
                .buttons_at
                .iter()
                .any(|(b, _)| *b == CornerButton::Console),
            "the desktop has no console button"
        );
        assert!(state_json(app.world()).contains("\"console_button\": null"));
        app.world_mut().resource_mut::<ConsoleButton>().available = true;
        app.update();
        assert_eq!(app.world().resource::<TouchHud>().console, Some(false));
        let (mx, my) = button(&app, CornerButton::Menu);
        let (hx, hy) = button(&app, CornerButton::Hide);
        let (x, y) = button(&app, CornerButton::Console);
        assert!(
            x > hx && hx > mx && y == hy && y == my,
            "☰, eye, console: {mx} {hx} {x}"
        );
        let r = app
            .world()
            .resource::<RideTouch>()
            .buttons_at
            .iter()
            .find(|(b, _)| *b == CornerButton::Console)
            .map(|(_, r)| *r)
            .unwrap();
        assert!(
            r.max.x - r.min.x >= 44.0 && r.max.y - r.min.y >= 44.0,
            "{r:?}"
        );
        let l0 = line(&app);
        take(&mut app);
        hold(&mut app, 1, x, y, 2);
        app.update();
        let c = app.world().resource::<ConsoleButton>().clone();
        assert!(c.request && c.taps == 1, "{c:?}");
        assert_eq!(line(&app), l0, "the button never steers");
        assert_eq!(take(&mut app), ThrottleKeys::default(), "… nor the power");
        assert!(
            !app.world().resource::<TouchHud>().hidden,
            "the eye is not hit"
        );
        // The app carried it out: the panel is open, the button shows it.
        {
            let mut c = app.world_mut().resource_mut::<ConsoleButton>();
            c.request = false;
            c.open = true;
        }
        app.update();
        assert_eq!(app.world().resource::<TouchHud>().console, Some(true));
        // The page's Devices button has the next square; a touch the page
        // did not take there does nothing in the ride.
        app.world_mut().resource_mut::<ConsoleButton>().devices = true;
        app.update();
        assert!(app.world().resource::<TouchHud>().devices);
        let (dx, dy) = button(&app, CornerButton::Devices);
        assert!(
            ((dx - x) - (x - hx)).abs() < 0.1 && dy == y,
            "{hx} {x} {dx}"
        );
        let l0 = line(&app);
        take(&mut app);
        hold(&mut app, 2, dx, dy, 2);
        app.update();
        assert_eq!(line(&app), l0, "the slot never steers");
        assert_eq!(take(&mut app), ThrottleKeys::default());
        // Left-handed: console, eye, ☰ from the left.
        crate::settings::save_setting(app.world_mut(), "controls.touch_hand", "left");
        app.update();
        let (mx, _) = button(&app, CornerButton::Menu);
        let (hx, _) = button(&app, CornerButton::Hide);
        let (x, _) = button(&app, CornerButton::Console);
        assert!(x < hx && hx < mx, "mirrored: {x} {hx} {mx}");
    }

    /// The hide button: the controls are not drawn (no chevrons, zone
    /// marks or tip) but every touch area works as before – steering,
    /// faster, slower; the state is saved, a note shows the first time
    /// only, and a second tap shows them again.
    #[test]
    fn hidden_controls_are_not_drawn_but_still_work() {
        let mut app = virtual_app();
        let hud = app.world().resource::<TouchHud>().clone();
        assert!(hud.buttons && hud.hints() && !hud.hidden, "{hud:?}");
        let (x, y) = button(&app, CornerButton::Hide);
        assert!(x < 200.0 && y < 100.0, "top left: {x} {y}");
        let l0 = line(&app);
        take(&mut app);
        hold(&mut app, 1, x, y, 2);
        app.update();
        let hud = app.world().resource::<TouchHud>().clone();
        assert!(hud.hidden && !hud.hints() && hud.shown, "{hud:?}");
        assert!(hud.buttons, "the two buttons stay");
        assert_eq!(hud.toast.as_deref(), Some(HIDDEN_NOTE));
        let settings = &app.world().resource::<UserSettings>().settings;
        assert_eq!(
            settings.get("controls.touch_controls").unwrap().to_string(),
            "hidden"
        );
        assert_eq!(line(&app), l0, "the button never steers");
        assert_eq!(
            take(&mut app),
            ThrottleKeys::default(),
            "… nor changes the power"
        );
        // Hidden: each area still does what it did.
        hold(&mut app, 2, 1000.0, 400.0, 1);
        assert!((line(&app) - l0 - TAP_LINE_STEP_M).abs() < 1e-6);
        hold(&mut app, 3, 200.0, 400.0, 1);
        assert!((line(&app) - l0).abs() < 1e-6);
        hold(&mut app, 4, 640.0, 100.0, 1);
        assert!(take(&mut app).up_pressed);
        hold(&mut app, 5, 640.0, 650.0, 1);
        assert!(take(&mut app).slower_pressed);
        // The feedback of a touch still shows.
        assert!(app.world().resource::<TouchHud>().power_flash.is_some());
        let json = state_json(app.world());
        assert!(json.contains("\"controls_hidden\": true"), "{json}");
        assert!(json.contains("\"hints_drawn\": false"), "{json}");
        assert!(json.contains("\"power\": true"), "{json}");
        // The note goes after a few seconds.
        for _ in 0..(TOAST_S / 0.02) as usize + 5 {
            app.update();
        }
        assert_eq!(app.world().resource::<TouchHud>().toast, None);
        // Shown again, hidden again: no second note.
        hold(&mut app, 6, x, y, 2);
        app.update();
        let hud = app.world().resource::<TouchHud>().clone();
        assert!(!hud.hidden && hud.hints(), "{hud:?}");
        hold(&mut app, 7, x, y, 2);
        app.update();
        let hud = app.world().resource::<TouchHud>().clone();
        assert!(hud.hidden && hud.toast.is_none(), "{hud:?}");
        // A finger that slides off the button does nothing.
        touch(&mut app, 8, TouchPhase::Started, x, y);
        app.update();
        touch(&mut app, 8, TouchPhase::Moved, x + 300.0, y + 300.0);
        app.update();
        touch(&mut app, 8, TouchPhase::Ended, x + 300.0, y + 300.0);
        app.update();
        app.update();
        assert!(app.world().resource::<TouchHud>().hidden);
    }

    /// `controls.touch_hand left` (spec 3.2.3 *Handedness*): the menu and
    /// hide buttons move to the top right – the hit test with them, the
    /// renderer's `TouchHud` says so, the eye still hides – and the sides
    /// never swap: the left half still steers left, the right half
    /// right, and the top left (where the buttons were) is a steering /
    /// faster place again.
    #[test]
    fn left_handed_buttons_move_to_the_top_right_and_the_sides_stay() {
        let mut app = virtual_app();
        let (rx, ry) = button(&app, CornerButton::Hide);
        assert!(rx < 200.0 && ry < 100.0, "right-handed: top left {rx} {ry}");
        crate::settings::save_setting(app.world_mut(), "controls.touch_hand", "left");
        app.update();
        let hud = app.world().resource::<TouchHud>().clone();
        assert!(hud.left_handed && hud.buttons, "{hud:?}");
        let (mx, my) = button(&app, CornerButton::Menu);
        let (x, y) = button(&app, CornerButton::Hide);
        assert!(mx > 1080.0 && my < 100.0, "☰ at the top right: {mx} {my}");
        assert!(
            x > 1000.0 && x < mx && y == my,
            "the eye left of ☰: {x} {y}"
        );
        let json = state_json(app.world());
        assert!(json.contains("\"hand\": \"left\""), "{json}");
        // The eye works where it is now drawn.
        let l0 = line(&app);
        take(&mut app);
        hold(&mut app, 1, x, y, 2);
        app.update();
        assert!(
            app.world().resource::<TouchHud>().hidden,
            "the eye hid them"
        );
        assert_eq!(line(&app), l0, "the button never steers");
        assert_eq!(take(&mut app), ThrottleKeys::default(), "… nor the power");
        hold(&mut app, 2, x, y, 2);
        app.update();
        assert!(!app.world().resource::<TouchHud>().hidden);
        // The sides are not mirrored.
        hold(&mut app, 3, 1000.0, 400.0, 1);
        assert!(
            (line(&app) - l0 - TAP_LINE_STEP_M).abs() < 1e-6,
            "right steers right"
        );
        hold(&mut app, 4, 200.0, 400.0, 1);
        assert!((line(&app) - l0).abs() < 1e-6, "left steers left");
        // The old place of the buttons is the faster zone again.
        take(&mut app);
        hold(&mut app, 5, rx, ry, 1);
        assert!(take(&mut app).up_pressed, "the top left is faster again");
        // Back to right-handed.
        crate::settings::save_setting(app.world_mut(), "controls.touch_hand", "right");
        app.update();
        assert!(!app.world().resource::<TouchHud>().left_handed);
        assert_eq!(button(&app, CornerButton::Hide), (rx, ry));
    }

    /// The menu button: always there on a touch device, a tap opens the
    /// menu the Esc key opens, a tap on it over the open menu closes it;
    /// it never steers or changes the power.
    #[test]
    fn the_menu_button_opens_and_closes_the_menu() {
        let mut app = App::new();
        // The ride of `app()` with the menu.
        let route = Route::test_loop();
        let core = ClientCore::new(route.clone(), "Ada Rider", Default::default());
        let mut server = FrameServer::new(route.clone(), 0, 0.0);
        server.send(&core.hello());
        app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                20,
            )))
            .insert_resource(RideView::new(route))
            .insert_resource(Ride {
                client: core,
                server,
            })
            .insert_resource(crate::RideAccess {
                client: |w| w.get_resource::<Ride>().map(|r| &r.client),
                client_mut: |w| {
                    w.get_resource_mut::<Ride>()
                        .map(|r| r.map_unchanged(|r| &mut r.client))
                },
                send: |w, bytes| {
                    if let Some(mut r) = w.get_resource_mut::<Ride>() {
                        r.server.send(&bytes);
                    }
                },
            })
            .add_systems(Update, step_ride.in_set(crate::RideViewSet))
            .add_plugins((
                crate::settings::SettingsPlugin,
                crate::weather::WeatherPlugin,
                crate::timemachine::TimeMachinePlugin,
                crate::riders_page::RidersPagePlugin,
                crate::menu::MenuPlugin,
                TouchSteerPlugin,
            ));
        for _ in 0..200 {
            app.update();
            if client(&app).rider_id().is_some() {
                break;
            }
        }
        app.world_mut()
            .resource_mut::<Ride>()
            .client
            .set_virtual_device(true);
        let open = |app: &App| app.world().resource::<ocw_render::menu::MenuView>().open;
        let settle = |app: &mut App| {
            for _ in 0..3 {
                app.update();
            }
        };
        // A desktop without a touch: no button yet (Esc opens the menu).
        app.update();
        assert!(!app.world().resource::<TouchHud>().buttons);
        // The first touch shows it (a phone shows it from the start).
        hold(&mut app, 1, 640.0, 400.0, 1);
        assert!(app.world().resource::<TouchHud>().buttons);
        let (x, y) = button(&app, CornerButton::Menu);
        assert!(x < 100.0 && y < 100.0, "top left: {x} {y}");
        let l0 = line(&app);
        take(&mut app);
        assert!(!open(&app));
        hold(&mut app, 2, x, y, 2);
        settle(&mut app);
        assert!(open(&app), "the tap opened the menu");
        assert_eq!(*app.world().resource::<InputContext>(), InputContext::Menu);
        let title = app
            .world()
            .resource::<ocw_render::menu::MenuView>()
            .title
            .clone();
        let hud = app.world().resource::<TouchHud>().clone();
        assert!(
            hud.buttons && hud.menu_open,
            "it stays over the menu: {hud:?}"
        );
        // Touch stays the HUD's form (the top panel keeps its height, the
        // button its place), but no hints are drawn under the menu.
        assert!(hud.shown && !hud.hints(), "{hud:?}");
        assert_eq!(button(&app, CornerButton::Menu), (x, y));
        // Over the menu the zones are off; the button closes it.
        hold(&mut app, 3, 640.0, 100.0, 1);
        assert_eq!(take(&mut app), ThrottleKeys::default());
        hold(&mut app, 4, x, y, 2);
        settle(&mut app);
        assert!(!open(&app), "the tap closed the menu");
        assert_eq!(*app.world().resource::<InputContext>(), InputContext::Ride);
        assert_eq!(app.world().resource::<RideTouch>().menu_taps, 2);
        assert_eq!(line(&app), l0, "the button never steers");
        assert_eq!(take(&mut app), ThrottleKeys::default());
        // The same page Esc / Start (the menu's Open action) opens.
        app.world_mut()
            .resource_mut::<crate::menu::MenuState>()
            .queue(ocw_client::menu::model::Action::Open);
        settle(&mut app);
        assert!(open(&app));
        assert_eq!(
            app.world().resource::<ocw_render::menu::MenuView>().title,
            title
        );
        // With the steering by touch off the menu button is still there.
        hold(&mut app, 5, x, y, 2);
        settle(&mut app);
        assert!(!open(&app));
        crate::settings::save_setting(app.world_mut(), "controls.touch_steer", "off");
        hold(&mut app, 6, 640.0, 400.0, 1);
        assert!(app.world().resource::<TouchHud>().buttons);
        assert!(!app.world().resource::<TouchHud>().shown);
    }

    #[test]
    fn a_tap_leans_one_step_with_manual_steering() {
        let mut app = app();
        app.world_mut()
            .resource_mut::<Ride>()
            .client
            .set_autodrive(false);
        hold(&mut app, 1, 1000.0, 500.0, 1);
        let lean = client(&app).lean().unwrap();
        assert!((lean - TAP_LEAN_STEP_RAD).abs() < 1e-9, "{lean}");
        // The lean stays.
        for _ in 0..10 {
            app.update();
        }
        assert_eq!(client(&app).lean(), Some(lean));
    }

    #[test]
    fn nothing_steers_with_the_setting_off_or_in_the_menu() {
        let mut app = app();
        crate::settings::save_setting(app.world_mut(), "controls.touch_steer", "off");
        let l0 = line(&app);
        hold(&mut app, 1, 1000.0, 500.0, 5);
        assert_eq!(line(&app), l0);
        assert!(!app.world().resource::<TouchHud>().shown);
        crate::settings::save_setting(app.world_mut(), "controls.touch_steer", "on");
        app.insert_resource(InputContext::Menu);
        // Down while the menu is open, still down after it closed:
        // ignored until lifted.
        touch(&mut app, 2, TouchPhase::Started, 1000.0, 500.0);
        app.update();
        app.insert_resource(InputContext::Ride);
        for _ in 0..5 {
            app.update();
        }
        touch(&mut app, 2, TouchPhase::Ended, 1000.0, 500.0);
        app.update();
        assert_eq!(line(&app), l0);
        assert!(app.world().resource::<TouchHud>().shown, "on: the hints");
    }

    #[test]
    fn two_fingers_orbit_the_camera_and_pinch_zooms() {
        let mut app = app();
        let l0 = line(&app);
        let o0 = *app.world().resource::<CameraOrbit>();
        touch(&mut app, 1, TouchPhase::Started, 300.0, 400.0);
        touch(&mut app, 2, TouchPhase::Started, 900.0, 400.0);
        app.update();
        // Dragged together 40 px to the right, then spread apart.
        touch(&mut app, 1, TouchPhase::Moved, 340.0, 400.0);
        touch(&mut app, 2, TouchPhase::Moved, 940.0, 400.0);
        app.update();
        let o1 = *app.world().resource::<CameraOrbit>();
        assert!(o1.yaw != o0.yaw, "orbited");
        touch(&mut app, 1, TouchPhase::Moved, 240.0, 400.0);
        touch(&mut app, 2, TouchPhase::Moved, 1040.0, 400.0);
        app.update();
        let o2 = *app.world().resource::<CameraOrbit>();
        assert!(o2.distance < o1.distance, "spread: closer");
        touch(&mut app, 1, TouchPhase::Ended, 240.0, 400.0);
        touch(&mut app, 2, TouchPhase::Ended, 1040.0, 400.0);
        app.update();
        assert_eq!(line(&app), l0, "left + right: no steering");
    }

    /// *Reset camera view after* (spec 3.2.6, decided 2026-12-16): the
    /// two fingers' drag and pinch are camera input like the mouse and the
    /// stick – with `2s` the orbit stays 2 s after the last move and then
    /// eases home, the direction and the zoom; with `never` it stays.
    #[test]
    fn two_finger_drag_and_pinch_follow_reset_camera_view_after() {
        use ocw_client::camera_stick::ResetAfter;
        use ocw_render::camera::{CameraFeel, OrbitControl};
        let near = |a: CameraOrbit, b: CameraOrbit| {
            ocw_client::camera_stick::short_way(a.yaw, b.yaw).abs() < 1e-3
                && (a.pitch - b.pitch).abs() < 1e-3
                && (a.distance - b.distance).abs() < 1e-2
        };
        for pinch in [false, true] {
            for after in [ResetAfter::S2, ResetAfter::Never] {
                let mut app = app();
                app.init_resource::<OrbitControl>()
                    .insert_resource(CameraFeel {
                        settings: ocw_client::camera_stick::Settings {
                            reset_after: after,
                            ..Default::default()
                        },
                        stick: true,
                    })
                    .add_systems(PostUpdate, ocw_render::camera::orbit_step);
                app.update();
                let home = CameraOrbit::default();
                assert_eq!(*app.world().resource::<CameraOrbit>(), home);
                touch(&mut app, 1, TouchPhase::Started, 300.0, 400.0);
                touch(&mut app, 2, TouchPhase::Started, 900.0, 400.0);
                app.update();
                let (dx, spread) = if pinch { (0.0, 150.0) } else { (60.0, 0.0) };
                touch(&mut app, 1, TouchPhase::Moved, 300.0 + dx - spread, 400.0);
                touch(&mut app, 2, TouchPhase::Moved, 900.0 + dx + spread, 400.0);
                app.update();
                let moved = *app.world().resource::<CameraOrbit>();
                let what = format!("pinch {pinch}, {after:?}: {moved:?}");
                assert!(!near(moved, home), "{what}");
                touch(&mut app, 1, TouchPhase::Ended, 300.0 + dx - spread, 400.0);
                touch(&mut app, 2, TouchPhase::Ended, 900.0 + dx + spread, 400.0);
                // 1.98 s after the move (the lift's frame included): there.
                for _ in 0..99 {
                    app.update();
                }
                assert_eq!(*app.world().resource::<CameraOrbit>(), moved, "{what}");
                for _ in 0..51 {
                    app.update();
                }
                let o = *app.world().resource::<CameraOrbit>();
                match after {
                    ResetAfter::Never => assert_eq!(o, moved, "{what}"),
                    _ => assert!(near(o, home), "{what}: {o:?}"),
                }
            }
        }
    }

    #[test]
    fn a_tap_on_a_fan_arrow_chooses_that_exit() {
        let mut app = app();
        app.world_mut().resource_mut::<RideView>().junction = Some(ocw_render::JunctionView {
            distance_m: 80.0,
            exits: [-90.0, 0.0, 90.0]
                .into_iter()
                .map(|a| ocw_render::ExitView {
                    angle_deg: a,
                    name: "Test road".into(),
                    dead_end: false,
                    unpaved: false,
                    steep: false,
                    not_built: false,
                })
                .collect(),
            selected: 1,
            default: 1,
            locked: false,
            route: None,
        });
        // The right arrow (the test route has no junction: the client
        // says no, but the tap is taken by the fan and never steers).
        let g = ocw_render::junction::fan_geometry(Vec2::new(1280.0, 720.0), 1.0);
        let l0 = line(&app);
        hold(&mut app, 1, g.pivot.x + 60.0, g.pivot.y - 2.0, 1);
        assert_eq!(line(&app), l0);
        let t = app.world().resource::<RideTouch>();
        assert_eq!((t.tapped_exit, t.last.tap), (Some(2), None));
    }

    /// Nothing takes a tap from the fan (spec 2.2.1): with the navi's box
    /// right over the arrows (it is not drawn there then) every arrow of a
    /// junction with two to six exits still chooses its exit, and the navi
    /// does not turn its page. The junction is `dev.junction`'s.
    #[test]
    fn what_lies_over_the_fan_takes_no_tap() {
        let mut app = app();
        app.insert_resource(ocw_render::navi_map::NaviMapInfo {
            rect: Some([0.0, 360.0, 1280.0, 360.0]),
            ..default()
        });
        let g = ocw_render::junction::fan_geometry(Vec2::new(1280.0, 720.0), 1.0);
        let mut id = 0;
        for n in crate::dev_junction::EXITS {
            app.world_mut()
                .insert_resource(crate::dev_junction::MadeUpJunction(Some(
                    crate::dev_junction::made_up(n, false),
                )));
            app.update();
            let j = app.world().resource::<RideView>().junction.clone().unwrap();
            let angles: Vec<f64> = j.exits.iter().map(|e| e.angle_deg).collect();
            for (i, slot) in ocw_render::junction::fan_slots(&angles).iter().enumerate() {
                let p = g.on_arm(*slot);
                id += 1;
                hold(&mut app, id, p.x, p.y, 1);
                app.update();
                let j = app.world().resource::<RideView>().junction.clone().unwrap();
                assert_eq!(j.selected, i, "{n} exits, arrow {i} at {p}");
            }
        }
        assert_eq!(app.world().resource::<RideTouch>().navi_taps, 0);
        // Without a junction the navi is there for the finger again.
        app.world_mut()
            .insert_resource(crate::dev_junction::MadeUpJunction(None));
        app.update();
        hold(&mut app, id + 1, g.pivot.x, g.pivot.y, 1);
        assert_eq!(app.world().resource::<RideTouch>().navi_taps, 1);
    }

    /// The pulses the touch system wrote (spec 3.2.3 *Haptics*).
    #[derive(Resource, Default)]
    struct Felt(Vec<u32>);

    fn feel(mut pulses: MessageReader<HapticPulse>, mut felt: ResMut<Felt>) {
        felt.0.extend(pulses.read().map(|p| p.ms));
    }

    /// `power`: the virtual trainer's power and `touch_steer on` (the
    /// faster / slower zones); else `auto` without a touch yet.
    fn haptic_app(power: bool) -> App {
        let mut app = if power { virtual_app() } else { app() };
        app.init_resource::<Felt>()
            .add_systems(Update, feel.after(touch_steer));
        app
    }

    fn felt(app: &mut App) -> Vec<u32> {
        std::mem::take(&mut app.world_mut().resource_mut::<Felt>().0)
    }

    /// TS6: a steering tap and a faster / slower step pulse 10 ms; a hold
    /// pulses only for its first step; `controls.haptics off` gives none.
    #[test]
    fn tap_steps_pulse_10_ms_and_holds_do_not_buzz() {
        let mut app = haptic_app(true);
        hold(&mut app, 1, 1000.0, 400.0, 1);
        assert_eq!(felt(&mut app), vec![10], "a steering tap");
        // Steering held for 0.5 s: no pulse at all (no tap step).
        hold(&mut app, 2, 200.0, 400.0, 25);
        assert_eq!(felt(&mut app), Vec::<u32>::new(), "a steering hold");
        // The faster / slower zones (the power is the virtual trainer's).
        hold(&mut app, 3, 900.0, 100.0, 1);
        assert_eq!(felt(&mut app), vec![10], "a faster tap");
        hold(&mut app, 4, 900.0, 650.0, 1);
        assert_eq!(felt(&mut app), vec![10], "a slower tap");
        // Held at the top: one pulse for the ramp's first step.
        hold(&mut app, 5, 900.0, 100.0, 30);
        assert_eq!(felt(&mut app), vec![10], "a faster hold");
        crate::settings::save_setting(app.world_mut(), "controls.haptics", "off");
        hold(&mut app, 6, 1000.0, 400.0, 1);
        assert_eq!(felt(&mut app), Vec::<u32>::new(), "haptics off");
        assert!(state_json(app.world()).contains("\"haptics\": false"));
    }

    /// Bug of 2026-12-23: "Del/Q < exit > PgDn/E" stood at a junction on a
    /// phone. Through the shared touch system and the drawn picker: a phone
    /// shows no exit keys – at the start, after a touch, with the touch
    /// hints gone after a click and with the touch steering off –, only once
    /// a key is pressed; the next touch takes them away. A desktop has them.
    #[test]
    fn a_phone_shows_no_exit_keys_without_a_keyboard() {
        use bevy::input::ButtonState;
        let phone_app = |phone: bool| {
            let mut app = app_with(|app| {
                app.insert_resource(crate::quality::QualityContext {
                    device: ocw_client::quality::DeviceInfo {
                        mobile: phone,
                        coarse_pointer: phone,
                        max_touch_points: if phone { 5 } else { 0 },
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .init_resource::<ocw_render::hud::RideKeys>()
                .add_plugins(ocw_render::junction::JunctionPlugin);
            });
            let exit = |a: f64| ocw_render::ExitView {
                angle_deg: a,
                name: "Test road".into(),
                dead_end: false,
                unpaved: false,
                steep: false,
                not_built: false,
            };
            app.world_mut().resource_mut::<RideView>().junction = Some(ocw_render::JunctionView {
                distance_m: 80.0,
                exits: vec![exit(-90.0), exit(0.0)],
                selected: 1,
                default: 1,
                locked: false,
                route: None,
            });
            app
        };
        let keys_shown = |app: &mut App| {
            app.update();
            app.update();
            let mut q = app.world_mut().query::<&Text>();
            q.iter(app.world()).any(|t| t.0.contains("exit"))
        };
        // As the window sends them (the input systems clear a press that
        // was only written into `ButtonInput`).
        let press = |app: &mut App, key_code: KeyCode| {
            for state in [ButtonState::Pressed, ButtonState::Released] {
                app.world_mut()
                    .write_message(bevy::input::keyboard::KeyboardInput {
                        key_code,
                        logical_key: bevy::input::keyboard::Key::Character("a".into()),
                        state,
                        text: None,
                        repeat: false,
                        window: Entity::PLACEHOLDER,
                    });
                app.update();
            }
        };
        let mut app = phone_app(true);
        assert!(!keys_shown(&mut app), "a phone at the start");
        hold(&mut app, 1, 1000.0, 400.0, 1);
        assert!(!keys_shown(&mut app), "after a touch");
        // (Later than the mouse a touch emulates.)
        for _ in 0..200 {
            app.update();
        }
        app.world_mut()
            .write_message(bevy::input::mouse::MouseButtonInput {
                button: MouseButton::Left,
                state: ButtonState::Pressed,
                window: Entity::PLACEHOLDER,
            });
        app.update();
        assert!(!app.world().resource::<TouchHud>().shown, "a click");
        assert!(!keys_shown(&mut app), "a click is no keyboard");
        crate::settings::save_setting(app.world_mut(), "controls.touch_steer", "off");
        assert!(!keys_shown(&mut app), "touch steering off");
        press(&mut app, KeyCode::KeyA);
        assert!(keys_shown(&mut app), "a keyboard in use");
        crate::settings::save_setting(app.world_mut(), "controls.touch_steer", "auto");
        assert!(keys_shown(&mut app), "still");
        hold(&mut app, 2, 1000.0, 400.0, 1);
        assert!(!keys_shown(&mut app), "touched again");
        let mut desktop = phone_app(false);
        assert!(keys_shown(&mut desktop), "the desktop");
    }

    /// TS6: the junction's choice locking pulses 20 ms, once, on a touch
    /// device; not on keys alone.
    #[test]
    fn the_junction_locking_pulses_20_ms_on_a_touch_device() {
        let junction = |locked| ocw_render::JunctionView {
            distance_m: if locked { 15.0 } else { 80.0 },
            exits: [-90.0, 0.0]
                .into_iter()
                .map(|a| ocw_render::ExitView {
                    angle_deg: a,
                    name: "Test road".into(),
                    dead_end: false,
                    unpaved: false,
                    steep: false,
                    not_built: false,
                })
                .collect(),
            selected: 1,
            default: 1,
            locked,
            route: None,
        };
        let set = |app: &mut App, locked| {
            app.world_mut().resource_mut::<RideView>().junction = Some(junction(locked));
            app.update();
        };
        // No touch yet (a desktop on keys): nothing.
        let mut app = haptic_app(false);
        set(&mut app, false);
        set(&mut app, true);
        assert_eq!(felt(&mut app), Vec::<u32>::new(), "no touch device");
        // After a touch: the lock is felt, once.
        let mut app = haptic_app(false);
        hold(&mut app, 1, 1000.0, 400.0, 1);
        felt(&mut app);
        set(&mut app, false);
        set(&mut app, true);
        set(&mut app, true);
        assert_eq!(felt(&mut app), vec![20]);
        let s = state_json(app.world());
        assert!(s.contains("\"haptic_last_ms\": 20"), "{s}");
    }

    /// A crossroads with 300 m arms: west (edge 0, towards the centre),
    /// east (1), north (2, -z) and south (3, +z); the free ride starts on
    /// the west arm 200 m before the centre, heading east.
    fn crossroads() -> std::sync::Arc<ocw_world::RoadNetwork> {
        use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
        let vertices = vec![
            [0.0, 0.0],
            [300.0, 0.0],
            [600.0, 0.0],
            [300.0, -300.0],
            [300.0, 300.0],
        ];
        let edges = [(0u32, 1u32), (1, 2), (1, 3), (1, 4)]
            .iter()
            .enumerate()
            .map(|(k, &(a, b))| Edge {
                id: EdgeId(700 + k as u64),
                from: VertexId(a),
                to: VertexId(b),
                points: vec![vertices[a as usize], vertices[b as usize]],
                class: RoadClass::Tertiary,
                name: Some(format!("Test road {k}")),
                width_m: 6.0,
                bridge: false,
                tunnel: false,
                dead_end_m: None,
                boundary: false,
                oneway: Oneway::No,
                bike: Default::default(),
                osm_way: k as i64,
                profile: Vec::new(),
            })
            .collect();
        std::sync::Arc::new(ocw_world::RoadNetwork::new(RoadGraph {
            edges,
            vertices,
            boundary_vertices: Default::default(),
        }))
    }

    /// A free ride towards the crossroads on the in-memory server, at 50
    /// frames a second with the trainer at 250 W, the exit choice sent
    /// every frame as the apps' `send_steer` does.
    struct Crossing {
        client: ClientCore,
        server: FrameServer,
        t: f64,
    }

    impl Crossing {
        fn new() -> Self {
            let net = crossroads();
            let client = ClientCore::free_ride(net.clone(), "Ada Rider", Default::default());
            let mut server = FrameServer::new(
                ocw_server::Course::FreeRide {
                    net,
                    start: ocw_sim::FreeRideStart {
                        edge: 0,
                        offset_m: 100.0,
                        forward: true,
                    },
                },
                0,
                0.0,
            );
            server.send(&client.hello());
            let mut c = Self {
                client,
                server,
                t: 0.0,
            };
            c.ride(0.5);
            assert!(c.client.rider_id().is_some(), "joined");
            c
        }

        fn frame(&mut self) {
            if (self.t * 4.0).fract() < 1e-6
                && let Some(m) = self
                    .client
                    .on_device_event(ocw_devices::DeviceEvent::Power {
                        watts: 250.0,
                        cadence_rpm: Some(90.0),
                        timestamp: Duration::from_secs_f64(self.t),
                    })
            {
                self.server.send(&m);
            }
            if let Some(m) = self.client.turn_message() {
                self.server.send(&m);
            }
            self.server.advance(0.02);
            for m in self.server.drain() {
                let _ = self.client.on_server_message(&m, self.t);
            }
            self.client.predict_step();
            self.t = ((self.t + 0.02) * 1000.0).round() / 1000.0;
        }

        fn ride(&mut self, s: f64) {
            for _ in 0..(s * 50.0).round() as usize {
                self.frame();
            }
        }

        /// Rides until the junction's fan is shown.
        fn ride_to_the_fan(&mut self) -> ocw_render::JunctionView {
            for _ in 0..(60 * 50) {
                if let Some(j) = self.client.junction_view() {
                    return j;
                }
                self.frame();
            }
            panic!("no junction ahead");
        }

        /// Rides through the junction: the heading (x, z) after it, on
        /// the client and on the server.
        fn through(&mut self) -> ([f64; 2], [f64; 2]) {
            // Past the junction (its fan gone), then a few seconds along
            // the exit (the arms end 300 m out, in a U-turn).
            for _ in 0..(60 * 50) {
                if self.client.junction_view().is_none() {
                    break;
                }
                self.frame();
            }
            self.ride(3.0);
            let own = self.client.rider_id().unwrap();
            let d = self.client.state().distance;
            let c = self.client.track().sample(d);
            let sd = self
                .server
                .server()
                .session()
                .rider_state(own)
                .unwrap()
                .distance;
            let s = self.server.server().session().track(own).sample(sd);
            (
                [c.direction[0], c.direction[1]],
                [s.direction[0], s.direction[1]],
            )
        }
    }

    /// Bug of 2026-11-30 ("the junction choices did not have an effect"),
    /// spec 2.2.1, 3.2.5: the exit keys and the gamepad's D-pad choose
    /// the same exit through the shared `free_ride_keys` – Delete / Q and
    /// D-pad left the left exit, Page Down / E and D-pad right the right
    /// one – and the rider takes it, on the client and on the server.
    #[test]
    fn junction_keys_and_d_pad_choose_the_exit_the_rider_takes() {
        let b = crate::bindings::ActiveBindings::default();
        // (name, key, pad button, the exit's heading (x, z) after it)
        type Case = (
            &'static str,
            Option<KeyCode>,
            Option<GamepadButton>,
            [f64; 2],
        );
        let cases: [Case; 6] = [
            ("Delete", Some(KeyCode::Delete), None, [0.0, -1.0]),
            ("Q", Some(KeyCode::KeyQ), None, [0.0, -1.0]),
            (
                "D-pad left",
                None,
                Some(GamepadButton::DPadLeft),
                [0.0, -1.0],
            ),
            ("Page Down", Some(KeyCode::PageDown), None, [0.0, 1.0]),
            ("E", Some(KeyCode::KeyE), None, [0.0, 1.0]),
            (
                "D-pad right",
                None,
                Some(GamepadButton::DPadRight),
                [0.0, 1.0],
            ),
        ];
        for (name, key, button, want) in cases {
            let mut c = Crossing::new();
            let fan = c.ride_to_the_fan();
            assert_eq!(fan.exits.len(), 3, "{fan:?}");
            let mut keys = ButtonInput::<KeyCode>::default();
            let mut pad = Gamepad::default();
            if let Some(k) = key {
                keys.press(k);
            }
            if let Some(p) = button {
                pad.digital_mut().press(p);
            }
            let t = c.t;
            let (msgs, said) = crate::controls::free_ride_keys(&b, &keys, [&pad], &mut c.client, t);
            assert!(msgs.is_empty(), "{name}: {msgs:?}");
            assert_eq!(said.len(), 1, "{name}: {said:?}");
            let j = c.client.junction_view().unwrap();
            assert_eq!(
                j.exits[j.selected].angle_deg.signum(),
                want[1],
                "{name}: {j:?}"
            );
            let (client, server) = c.through();
            for (side, dir) in [("client", client), ("server", server)] {
                assert!(
                    dir[0].abs() < 0.05 && dir[1] * want[1] > 0.99,
                    "{name}: {side} heads {dir:?}, wanted {want:?}"
                );
            }
        }
    }

    /// Spec 2.2.1 (2026-12-20): through the shared key glue, the right
    /// key / D-pad right turns the choice clockwise and the left one
    /// counterclockwise, wrapping around the three ways of the crossing:
    /// right twice from straight on comes round to the left exit, and the
    /// rider takes it, on the client and on the server.
    #[test]
    fn exit_keys_turn_the_choice_around_the_junction_and_wrap() {
        let b = crate::bindings::ActiveBindings::default();
        let press = |c: &mut Crossing, key: Option<KeyCode>, button: Option<GamepadButton>| {
            let mut keys = ButtonInput::<KeyCode>::default();
            let mut pad = Gamepad::default();
            if let Some(k) = key {
                keys.press(k);
            }
            if let Some(p) = button {
                pad.digital_mut().press(p);
            }
            let t = c.t;
            crate::controls::free_ride_keys(&b, &keys, [&pad], &mut c.client, t);
            // -1 left, 0 straight, 1 right (`signum` of 0.0 is 1).
            let j = c.client.junction_view().unwrap();
            let a = j.exits[j.selected].angle_deg;
            if a.abs() < 30.0 { 0 } else { a.signum() as i32 }
        };
        let right = (Some(KeyCode::PageDown), None);
        let left = (None, Some(GamepadButton::DPadLeft));
        // Clockwise: straight → right → (wrap) left → straight.
        let mut c = Crossing::new();
        c.ride_to_the_fan();
        assert_eq!(press(&mut c, right.0, right.1), 1);
        assert_eq!(
            press(&mut c, right.0, right.1),
            -1,
            "wraps to the left exit"
        );
        assert_eq!(press(&mut c, right.0, right.1), 0, "and on to straight");
        // Counterclockwise: straight → left → (wrap) right.
        assert_eq!(press(&mut c, left.0, left.1), -1);
        assert_eq!(press(&mut c, left.0, left.1), 1, "wraps to the right exit");
        // Right twice from straight: the left exit, taken on both sides.
        let mut c = Crossing::new();
        c.ride_to_the_fan();
        press(&mut c, right.0, right.1);
        assert_eq!(press(&mut c, right.0, right.1), -1);
        let (client, server) = c.through();
        for (side, dir) in [("client", client), ("server", server)] {
            assert!(
                dir[0].abs() < 0.05 && dir[1] < -0.99,
                "{side} heads {dir:?}, wanted the left exit"
            );
        }
    }

    /// The same with the touch fan (spec 2.2.1, 3.2.3): a tap on the left
    /// / right arrow chooses that exit, and the rider takes it on both
    /// sides.
    #[test]
    fn a_tap_on_the_fan_chooses_the_exit_the_rider_takes() {
        fn write_junction(ride: Res<CrossingRide>, mut view: ResMut<RideView>) {
            view.junction = ride.0.client.junction_view();
        }
        #[derive(Resource)]
        struct CrossingRide(Crossing);
        for (dx, want) in [(-60.0f32, -1.0f64), (60.0, 1.0)] {
            let mut c = Crossing::new();
            c.ride_to_the_fan();
            let mut app = App::new();
            app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
                .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                    20,
                )))
                .insert_resource(RideView::new(Route::test_loop()))
                .insert_resource(CrossingRide(c))
                .insert_resource(crate::RideAccess {
                    client: |w| w.get_resource::<CrossingRide>().map(|r| &r.0.client),
                    client_mut: |w| {
                        w.get_resource_mut::<CrossingRide>()
                            .map(|r| r.map_unchanged(|r| &mut r.0.client))
                    },
                    send: |w, bytes| {
                        if let Some(mut r) = w.get_resource_mut::<CrossingRide>() {
                            r.0.server.send(&bytes);
                        }
                    },
                })
                .add_systems(Update, write_junction.in_set(crate::RideViewSet))
                .add_plugins((crate::settings::SettingsPlugin, TouchSteerPlugin));
            app.update();
            let g = ocw_render::junction::fan_geometry(Vec2::new(1280.0, 720.0), 1.0);
            hold(&mut app, 1, g.pivot.x + dx, g.pivot.y - 2.0, 1);
            let mut c = app.world_mut().remove_resource::<CrossingRide>().unwrap().0;
            let j = c.client.junction_view().unwrap();
            assert_eq!(j.exits[j.selected].angle_deg.signum(), want, "{dx}: {j:?}");
            let (client, server) = c.through();
            for (side, dir) in [("client", client), ("server", server)] {
                assert!(
                    dir[0].abs() < 0.05 && dir[1] * want > 0.99,
                    "tap {dx}: {side} heads {dir:?}"
                );
            }
        }
    }
}
