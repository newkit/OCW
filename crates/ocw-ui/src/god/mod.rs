//! God mode – "Unicorn mode" in the UI (spec §14 Phase 13): the rider
//! leaves the road and flies through the world as a unicorn. Shared by the
//! desktop and the browser app since Phase 13 G5 (v3.37; the way Phase 10
//! B6 shared the menus): both apps add [`GodPlugin`] and reach their ride
//! through [`crate::RideAccess`].
//!
//! [`state`] is the Bevy-free client side (state machine, flight, poses,
//! glides, the others' unicorns; inside `ClientCore`), [`input`] the key
//! and gamepad mapping, [`pointer`] the look with the free pointer,
//! [`touch`] the touch controls, [`touchpad`] the two-finger look of a
//! touchpad; this module is the Bevy glue: the keys (G, Shift + G, C, the gamepad chord), the flight
//! each frame (terrain, buildings and the world set's limits from the
//! renderer's resources), the poses to the server, the [`RideView`]'s
//! flight and unicorns,
//! and the console commands `god`, `god.pose`, `god.cruise`, `god.view`,
//! `god.trail`, `god.invert`, `god.flight`, `god.touchpad`,
//! `god.touchpad_reverse`, `god.scroll`, `god.pointer`, `ride.riders`.
//! [`inspect`] is the inspection (G3: the panel on I, the pins on B,
//! `god.pins`; P is the photo key).
//!
//! **The pointer is never caught** (spec §14 Phase 13B *The pointer is
//! never caught*): nothing here locks, confines or hides it, on no
//! platform; moving it over the window looks around, without a button.
//!
//! **Looking around works without the touchpad's pointer** (13B
//! *Touchpad*): two-finger scrolling turns the view, and the look keys
//! ([`ocw_client::bindings::LOOK_KEYS`]: A / D, F / X) turn it while the system blocks the touchpad because a key is held.
//!
//! The server decides who may fly (spec §14 Phase 13A / G4: anyone on the
//! local servers, the host in a shared ride, nobody in an organizer's
//! session) – on the desktop and in the browser alike.

pub mod input;
pub mod inspect;
pub use ocw_client::god_state as state;
pub mod pointer;
pub mod touch;
pub mod touchpad;

use bevy::ecs::system::SystemParam;
use bevy::input::gestures::PinchGesture;
use bevy::input::keyboard::KeyboardInput;
use bevy::input::mouse::{AccumulatedMouseMotion, MouseScrollUnit, MouseWheel};
use bevy::input::touch::TouchPhase;
use bevy::prelude::*;
use bevy::window::{CursorLeft, CursorMoved, PrimaryWindow};
use clap::{Arg, Command, value_parser};
use ocw_client::client::ClientCore;
use ocw_render::RideView;
use ocw_render::camera::FlightOrbit;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_render::menu::InputContext;
use ocw_sim::god::{Bounds, FlightInput, FlightModel};

use self::state::Phase;
use input::{FlightKeys, GodKey, KeyRole, LayoutKeys, PadFlight};
use touchpad::{Scroll, ScrollContext, TouchpadLook, TouchpadSense, WheelNote};

/// The name in the menu and the HUD (spec §14 Phase 13H, Q6: decided;
/// the console command stays `god`).
pub const MENU_NAME: &str = "Unicorn mode";

/// The keys line of the flight HUD.
pub const KEYS: &str = "Up/Down: faster/slower, {rider}: the rider's watts, Left/Right: bank, +/-: climb/descend, mouse, two fingers or A/D/F/X: look around (L: ahead), Shift: boost, Ctrl: precise, wheel or pinch: speed, G: land, Shift+G: fly back, C: first person, I: inspection, B: pin, P: photo | ` or F12: console";

/// The keys line of the hover model (`controls.god_flight hover`).
pub const KEYS_HOVER: &str = "arrows: fly, +/-: up/down, {rider}: the rider's watts, mouse, two fingers or A/D/F/X: look, Shift: boost, Ctrl: precise, wheel or pinch: speed, G: land, Shift+G: fly back, C: first person, I: inspection, B: pin, P: photo | ` or F12: console";

/// A keys line with the keys bound to the rider's watts ("O/K").
fn keys_line(line: &str, b: Option<&crate::bindings::ActiveBindings>) -> String {
    use ocw_client::bindings::{Action, hud_key};
    let default = crate::bindings::ActiveBindings::default();
    let b = b.unwrap_or(&default);
    let key = |a| hud_key(b.first_key(a));
    let pair = format!(
        "{}/{}",
        key(Action::RiderPowerUp),
        key(Action::RiderPowerDown)
    );
    line.replace("{rider}", &pair)
}

pub struct GodPlugin;

impl Plugin for GodPlugin {
    fn build(&self, app: &mut App) {
        crate::configure_sets(app);
        app.add_message::<KeyboardInput>()
            .add_message::<MouseWheel>()
            .add_message::<PinchGesture>()
            .add_message::<CursorMoved>()
            .add_message::<CursorLeft>()
            .init_resource::<WheelSource>()
            .init_resource::<ScrollFeed>()
            .init_resource::<PointerFeed>()
            .init_resource::<PointerWay>()
            .init_resource::<LookOff>()
            .init_resource::<FlightSettings>()
            .init_resource::<Cruise>()
            .init_resource::<FlightTouch>()
            .init_resource::<FlightLayout>()
            .init_resource::<FlightFrame>()
            .init_resource::<GodStatus>()
            .init_resource::<LandingTimer>()
            .init_resource::<inspect::Inspector>()
            // After the app's view (the flight and the unicorns go into
            // it), before the menu reads it.
            .add_systems(
                Update,
                (
                    layout_keys,
                    god_keys,
                    (feed_scroll, feed_pointer),
                    follow_pointer,
                    gather_flight,
                    fly,
                    inspect::inspect,
                    update_view,
                    inspect::update_view,
                )
                    .chain()
                    .in_set(crate::ViewExtrasSet),
            );
        register_commands(app);
        inspect::register_commands(app);
    }
}

/// Flight options (Settings → Controls): invert Y, plane or hover, the
/// touchpad's look.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct FlightSettings {
    pub invert_y: bool,
    pub model: FlightModel,
    /// Two fingers on a touchpad turn the view (`controls.touchpad_look`).
    pub touchpad: TouchpadLook,
    /// … the other way round (`controls.touchpad_reverse`).
    pub touchpad_reverse: bool,
}

/// What the browser says about its latest wheel event (set by the web app
/// from the page's `WheelEvent`; `None` on the desktop).
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct WheelSource(pub Option<WheelNote>);

/// Two-finger scrolling from the console (`god.scroll`, for scenes and
/// videos): pixels per second (right, down) and the seconds left.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct ScrollFeed(pub Option<(f32, f32, f64)>);

/// The mouse from the console (`god.pointer`, for scenes and videos): the
/// place, and pixels per second (right, down) with the seconds left.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct PointerFeed {
    at: Option<Vec2>,
    way: Option<(Vec2, f64)>,
}

/// The + / − keys of the keyboard's layout ([`LayoutKeys`]).
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct FlightLayout(pub LayoutKeys);

/// Where god mode is this frame (refreshed by the god-mode systems; for
/// the systems that do not reach the client).
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct GodStatus {
    /// Flying, or landing / taking off (`GodCore::active`).
    pub active: bool,
    /// Flying (the unicorn is steered).
    pub flying: bool,
    /// Asked the server to enter.
    pub asking: bool,
}

impl GodStatus {
    fn of(c: &ClientCore) -> Self {
        let g = c.god();
        Self {
            active: g.active(),
            flying: g.flying(),
            asking: matches!(g.phase(), Phase::Asking(_)),
        }
    }
}

/// Notes where god mode is. With the flight's end the console's orbit
/// around the unicorn ends too ([`FlightOrbit`]).
pub fn set_status(world: &mut World, s: GodStatus) {
    let Some(mut status) = world.get_resource_mut::<GodStatus>() else {
        return;
    };
    let ended = status.active && !s.active;
    status.set_if_neq(s);
    if ended {
        drop_orbit(world);
    }
}

/// Back to the normal flight camera, which looks along the view.
fn drop_orbit(world: &mut World) {
    if let Some(mut o) = world.get_resource_mut::<FlightOrbit>() {
        o.set_if_neq(FlightOrbit(None));
    }
}

/// The way the free pointer went over the window this frame while the
/// flight has it (logical px; [`pointer::PointerLook`]).
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
struct PointerWay(Vec2);

/// How far the view looks off straight ahead, as pointer movement (logical
/// px, right and down; [`pointer::Frame::off`]), after the last frame.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
struct LookOff(Vec2);

impl LookOff {
    fn of(f: &ocw_sim::god::Flight, invert_y: bool) -> Self {
        let (yaw, pitch) = match f.model {
            FlightModel::Plane => (f.look[0], f.look[1]),
            // It turns on for ever; its pitch goes back to the horizon.
            FlightModel::Hover => (0.0, f.pitch),
        };
        let down = if invert_y { pitch } else { -pitch };
        let px = |rad: f64| (rad / input::LOOK_RAD_PER_PX) as f32;
        Self(Vec2::new(px(-yaw), px(down)))
    }
}

/// When the landing spot below the unicorn was looked up last (s).
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
struct LandingTimer(f64);

/// The frame's flight input from keys, pads, mouse and touch
/// ([`gather_flight`]), applied to the client by [`fly`].
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct FlightFrame {
    pub input: FlightInput,
    /// The view's turn (yaw, pitch; rad).
    pub look: (f64, f64),
    /// Steps of the speed scale (wheel, pinch).
    pub wheel: f64,
    /// L or the middle button: look ahead again.
    pub recentre: bool,
}

/// Learns the + / − keys from what they type (spec §14 Phase 13B: the
/// German `+` is the US `]`; in the browser the logical key is the
/// `KeyboardEvent.key`), every frame, also outside the flight.
fn layout_keys(mut events: MessageReader<KeyboardInput>, mut layout: ResMut<FlightLayout>) {
    for e in events.read() {
        layout
            .0
            .on_key(e.key_code, &e.logical_key, e.state.is_pressed());
    }
}

/// When the last touch was (s, game time): the touch controls are shown
/// for a while after it (spec §3.2.2).
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct FlightTouch {
    pub last_s: Option<f64>,
}

/// A steady flight input from the console (`god.cruise`, for scenes and
/// videos): forward, climb, turn rate (rad/s).
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct Cruise(pub Option<(f64, f64, f64)>);

/// Run condition: not flying (the riding keys do nothing in god mode).
pub fn not_flying(world: &World) -> bool {
    crate::client(world).is_none_or(|c| !c.god().active())
}

/// The ride's keys count (the menu, console and workshop are closed).
fn ride_keys(world: &World) -> bool {
    world
        .get_resource::<InputContext>()
        .is_none_or(|c| *c == InputContext::Ride)
}

/// Prints a line to the console (if there is one).
fn print(world: &mut World, line: impl Into<String>) {
    if let Some(mut c) = world.get_resource_mut::<ConsoleState>() {
        c.print(line);
    }
}

/// What a god-mode request asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    On,
    Off,
    Toggle,
    Back,
}

/// Asks for god mode on the client: the message to send, if any, or why
/// not. Leaving first looks up the landing spot below the unicorn.
pub fn ask(c: &mut ClientCore, what: Ask, now: f64) -> Result<Option<Vec<u8>>, String> {
    let phase = c.god().phase();
    let flying = c.god().flying();
    match what {
        Ask::On | Ask::Toggle if phase == Phase::Riding => {
            if c.rider_id().is_none() {
                return Err("not joined yet".into());
            }
            if !c.may_use_god() {
                return Err("unicorn mode: only the host of this shared ride may use it".into());
            }
            Ok(c.god_mut().request_enter(now))
        }
        Ask::Off | Ask::Toggle | Ask::Back if flying => {
            let p = c.god().flight().pos;
            let yaw = c.god().flight().yaw;
            let spot = c.landing(p[0], p[2], yaw);
            c.god_mut().set_landing_at(spot);
            // Not on water, buildings or obstacles (spec §14 Phase 13A,
            // Q8 (a)): the ring is red, the unicorn flies on.
            if what != Ask::Back
                && let Some(why) = c.god().landing_refused()
            {
                return Err(format!("cannot land here: {why}"));
            }
            Ok(c.god_mut().request_leave(what == Ask::Back, now))
        }
        Ask::On => Err("already in unicorn mode".into()),
        _ if matches!(phase, Phase::Asking(_) | Phase::Leaving { .. }) => Ok(None),
        _ => Err("not in unicorn mode".into()),
    }
}

/// Asks on the app's client and sends the request.
fn send_ask(world: &mut World, what: Ask) -> Result<String, String> {
    let now = crate::now(world);
    crate::with_client(world, |c| Ok(((), ask(c, what, now)?)))?;
    // The server answers (printed when it does).
    Ok(String::new())
}

/// G toggles, Shift + G flies back, the gamepad's Select + North / West;
/// C switches to first person.
fn god_keys(world: &mut World) {
    if !ride_keys(world) {
        return;
    }
    // G and C, or their bound keys and pad buttons (spec 3.2.5: a pad
    // binding works exactly like the key); the pad's Select chords stay
    // too.
    use ocw_client::bindings::Action;
    let g = crate::bindings::world_just_pressed(world, Action::GodMode);
    let c_key = crate::bindings::world_just_pressed(world, Action::Camera);
    let shift = world
        .get_resource::<ButtonInput<KeyCode>>()
        .is_some_and(|k| k.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]));
    let (select, north, west) = {
        let mut q = world.query::<&Gamepad>();
        let pads: Vec<&Gamepad> = q.iter(world).collect();
        (
            pads.iter().any(|p| p.pressed(GamepadButton::Select)),
            pads.iter().any(|p| p.just_pressed(GamepadButton::North)),
            pads.iter().any(|p| p.just_pressed(GamepadButton::West)),
        )
    };
    let Some(c) = crate::client(world) else {
        return;
    };
    let what = match input::god_key(g, shift, select, north, west) {
        GodKey::None => None,
        GodKey::Toggle => Some(Ask::Toggle),
        GodKey::FlyBack => c.god().flying().then_some(Ask::Back),
    };
    if let Some(what) = what
        && let Err(e) = send_ask(world, what)
    {
        print(world, e);
    }
    if c_key
        && let Some(mut c) = crate::client_mut(world)
        && c.god().active()
    {
        let fp = c.god_mut().toggle_first_person();
        info!(
            "unicorn mode: {} view",
            if fp { "first-person" } else { "flight" }
        );
    }
    if let Some(c) = crate::client(world) {
        let s = GodStatus::of(c);
        set_status(world, s);
    }
}

/// The keys of the flight: the arrows (and W A S D, Q3) by position, + / −
/// by what they type.
pub fn flight_keys(keys: &ButtonInput<KeyCode>, layout: &LayoutKeys) -> FlightKeys {
    let any = |k: &[KeyCode]| keys.any_pressed(k.iter().copied());
    let pressed = |k: KeyCode| keys.pressed(k);
    let wasd = input::WASD_FLIES;
    FlightKeys {
        up: any(&[KeyCode::ArrowUp]) || (wasd && any(&[KeyCode::KeyW])),
        down: any(&[KeyCode::ArrowDown]) || (wasd && any(&[KeyCode::KeyS])),
        left: any(&[KeyCode::ArrowLeft]) || (wasd && any(&[KeyCode::KeyA])),
        right: any(&[KeyCode::ArrowRight]) || (wasd && any(&[KeyCode::KeyD])),
        plus: layout.held(KeyRole::Plus, &pressed),
        minus: layout.held(KeyRole::Minus, &pressed),
        shift: any(&[KeyCode::ShiftLeft, KeyCode::ShiftRight]),
        ctrl: any(&[KeyCode::ControlLeft, KeyCode::ControlRight]),
    }
}

/// The look keys held (right, up; −1 … 1): A / D and F / X by position. A
/// key the user bound to an action that works in flight is that action's.
pub fn look_keys(
    keys: &ButtonInput<KeyCode>,
    bindings: Option<&crate::bindings::ActiveBindings>,
) -> (f32, f32) {
    let held = |name: &str| {
        !bindings.is_some_and(|b| b.key_bound_in_flight(name))
            && crate::bindings::key_code(name).is_some_and(|k| keys.pressed(k))
    };
    let axis = |plus, minus| f32::from(i8::from(held(plus)) - i8::from(held(minus)));
    let [left, right, up, down] = ocw_client::bindings::LOOK_KEYS;
    (axis(right, left), axis(up, down))
}

/// A gamepad's flight controls; the triggers are read above their resting
/// value ([`ocw_client::input::trigger_pull`]: pads differ in what a
/// released trigger reads).
pub fn pad_flight(p: &Gamepad, rest: &mut [Option<f32>; 2]) -> PadFlight {
    use ocw_client::input::trigger_pull;
    let axis = |a| p.get(a).unwrap_or(0.0);
    let button = |b| p.get(b).unwrap_or(0.0);
    PadFlight {
        left_x: axis(GamepadAxis::LeftStickX),
        left_y: axis(GamepadAxis::LeftStickY),
        right_x: axis(GamepadAxis::RightStickX),
        right_y: axis(GamepadAxis::RightStickY),
        right_trigger: trigger_pull(button(GamepadButton::RightTrigger2), &mut rest[0]),
        left_trigger: trigger_pull(button(GamepadButton::LeftTrigger2), &mut rest[1]),
        south: p.pressed(GamepadButton::South),
    }
}

/// The world set's box `(min, max)` grown to the far view's extent
/// (`[x0, z0, x1, z1]`); `None` while both are empty.
fn with_far_view(
    (mut min, mut max): ([f64; 2], [f64; 2]),
    far: Option<[f64; 4]>,
) -> Option<Bounds> {
    if let Some(f) = far {
        min = [min[0].min(f[0]), min[1].min(f[1])];
        max = [max[0].max(f[2]), max[1].max(f[3])];
    }
    (min[0] <= max[0] && min[1] <= max[1]).then_some(Bounds { min, max })
}

/// The world set's area – with the far view's (spec 4.7.4 S-3b: a
/// streamed world's tiles come as the unicorn flies over its far view) –,
/// else the route's (grown by 3 km).
fn flight_bounds(
    packages: Option<&ocw_render::package::PackageWorld>,
    far: Option<[f64; 4]>,
    view: Option<&RideView>,
) -> Option<Bounds> {
    if let Some(b) = packages.and_then(|w| with_far_view(w.set.bounds(), far)) {
        return Some(b);
    }
    let (min, max) = ocw_render::route_bounds(&view?.route);
    (min[0] <= max[0]).then(|| Bounds { min, max }.grown(3_000.0))
}

/// The box around `b` (drawn metres) in the session's metres (`to_session`
/// maps one into the other).
fn session_bounds(b: Bounds, to_session: &ocw_world::world_set::Frame) -> Bounds {
    let corners = [
        [b.min[0], b.min[1]],
        [b.min[0], b.max[1]],
        [b.max[0], b.min[1]],
        [b.max[0], b.max[1]],
    ]
    .map(|p| to_session.apply(p));
    let mut out = Bounds {
        min: corners[0],
        max: corners[0],
    };
    for c in &corners[1..] {
        out.min = [out.min[0].min(c[0]), out.min[1].min(c[1])];
        out.max = [out.max[0].max(c[0]), out.max[1].max(c[1])];
    }
    out
}

/// The input devices of the flight.
type InputParams<'w> = (
    Option<Res<'w, ButtonInput<KeyCode>>>,
    Option<Res<'w, ButtonInput<MouseButton>>>,
    Res<'w, PointerWay>,
);

/// The wheel, the touchpad's gestures and what they are read with.
#[derive(SystemParam)]
struct ScrollParams<'w, 's> {
    wheel: MessageReader<'w, 's, MouseWheel>,
    pinch: MessageReader<'w, 's, PinchGesture>,
    source: Res<'w, WheelSource>,
    sense: Local<'s, TouchpadSense>,
}

impl ScrollParams<'_, '_> {
    /// Forgets the frame's events (not flying, or the menu has them).
    fn skip(&mut self) {
        self.wheel.clear();
        self.pinch.clear();
    }

    /// The frame's look (mouse pixels) and speed steps.
    fn read(
        &mut self,
        settings: &FlightSettings,
        ctrl: bool,
        scale: f32,
        now_s: f64,
    ) -> ((f32, f32), f64) {
        let context = ScrollContext {
            now_s,
            scale,
            ctrl,
            note: self.source.0,
            look: settings.touchpad,
            reverse: settings.touchpad_reverse,
        };
        let (mut look, mut steps) = ((0.0, 0.0), 0.0);
        for e in self.wheel.read() {
            let scroll = Scroll {
                lines: e.unit == MouseScrollUnit::Line,
                x: e.x,
                y: e.y,
            };
            let r = self.sense.read(&scroll, &context);
            look.0 += r.look_px.0;
            look.1 += r.look_px.1;
            steps += r.steps;
        }
        for p in self.pinch.read() {
            steps += touchpad::pinch_steps(p.0);
        }
        (look, steps)
    }
}

/// Writes the console's two-finger scrolling ([`ScrollFeed`]) as a
/// touchpad's events, so scenes and videos go the way of the real ones.
fn feed_scroll(
    time: Res<Time>,
    windows: Query<(Entity, &Window), With<PrimaryWindow>>,
    mut feed: ResMut<ScrollFeed>,
    mut wheel: MessageWriter<MouseWheel>,
) {
    let Some((x, y, left)) = feed.0 else { return };
    let dt = time.delta_secs_f64().min(left);
    let (window, scale) = windows
        .single()
        .map_or((Entity::PLACEHOLDER, 1.0), |(e, w)| {
            (e, w.resolution.base_scale_factor())
        });
    let k = dt as f32 * scale;
    wheel.write(MouseWheel {
        unit: MouseScrollUnit::Pixel,
        x: x * k,
        y: y * k,
        window,
        phase: TouchPhase::Moved,
    });
    let left = left - dt;
    feed.0 = (left > 0.0).then_some((x, y, left));
}

/// Writes the console's mouse ([`PointerFeed`]) as the window's cursor
/// messages, from the middle of the window on, inside it.
fn feed_pointer(
    time: Res<Time>,
    windows: Query<(Entity, &Window), With<PrimaryWindow>>,
    mut feed: ResMut<PointerFeed>,
    mut moves: MessageWriter<CursorMoved>,
) {
    let Some((way, left)) = feed.way else { return };
    let (window, size) = windows
        .single()
        .map_or((Entity::PLACEHOLDER, Vec2::new(1280.0, 720.0)), |(e, w)| {
            (e, Vec2::new(w.width(), w.height()))
        });
    let start = feed.at.unwrap_or(size / 2.0);
    if feed.at.is_none() {
        moves.write(CursorMoved {
            window,
            position: start,
            delta: None,
        });
    }
    let dt = time.delta_secs_f64().min(left);
    let position = (start + way * dt as f32).clamp(Vec2::ZERO, size);
    moves.write(CursorMoved {
        window,
        position,
        delta: Some(position - start),
    });
    let left = left - dt;
    *feed = PointerFeed {
        at: Some(position),
        way: (left > 0.0).then_some((way, left)),
    };
}

/// What [`follow_pointer`] reads.
type PointerParams<'w, 's> = (
    MessageReader<'w, 's, CursorMoved>,
    MessageReader<'w, 's, CursorLeft>,
    Option<Res<'w, AccumulatedMouseMotion>>,
    Option<Res<'w, ButtonInput<MouseButton>>>,
    Option<Res<'w, bevy::input::touch::Touches>>,
);

/// … and the state it depends on.
type PointerStates<'w> = (
    Option<Res<'w, InputContext>>,
    Res<'w, GodStatus>,
    Option<Res<'w, crate::UiPlatform>>,
    Res<'w, LookOff>,
);

/// A finger also moves an emulated pointer (Windows, browsers), and for a
/// moment after it was lifted (s): that is not the mouse.
const TOUCH_POINTER_S: f64 = 0.5;

/// Follows the free pointer over the window ([`pointer::PointerLook`]):
/// every frame, so neither the flight's first frame nor the one after a
/// closed menu jumps; its way counts only in the flight and in the ride's
/// input context.
fn follow_pointer(
    time: Res<Time>,
    (mut moves, mut left, motion, buttons, touches): PointerParams,
    windows: Query<&Window, With<PrimaryWindow>>,
    (context, status, platform, off): PointerStates,
    (mut look, mut touched_s): (Local<pointer::PointerLook>, Local<Option<f64>>),
    mut way: ResMut<PointerWay>,
) {
    let now = time.elapsed_secs_f64();
    if touches.is_some_and(|t| t.iter().next().is_some() || t.iter_just_released().next().is_some())
    {
        *touched_s = Some(now);
    }
    let touching = touched_s.is_some_and(|t| now - t < TOUCH_POINTER_S);
    let places: Vec<Vec2> = moves.read().map(|m| m.position).collect();
    let window = windows.single().ok();
    let step = look.step(&pointer::Frame {
        moves: places,
        left: left.read().count() > 0,
        over: window.is_some_and(|w| w.cursor_position().is_some()),
        held: buttons.is_some_and(|b| b.pressed(MouseButton::Left)),
        focused: window.is_none_or(|w| w.focused),
        raw: motion.map_or(Vec2::ZERO, |m| m.delta),
        size: window.map_or(Vec2::new(1280.0, 720.0), |w| {
            Vec2::new(w.width(), w.height())
        }),
        enabled: status.active && !touching && ocw_render::menu::ride_input(context),
        browser: platform.is_some_and(|p| p.0 == crate::Platform::Browser),
        off: off.0,
        dt: time.delta_secs(),
    });
    way.set_if_neq(PointerWay(step));
}

/// The fingers on the screen and the window's size (touch flight).
type TouchParams<'w, 's> = (
    Option<Res<'w, bevy::input::touch::Touches>>,
    Query<'w, 's, &'static Window, With<PrimaryWindow>>,
    ResMut<'w, FlightTouch>,
);

/// The resting values of each gamepad's triggers.
type TriggerRest = std::collections::HashMap<Entity, [Option<f32>; 2]>;

/// The flight's input this frame, only in the ride's input context: keys
/// (+ / − by what they type; the look keys), gamepads, the pointer
/// ([`follow_pointer`]), the wheel, a touchpad's two fingers and pinch,
/// touch (spec §3.2.2: the left half steers, the right half looks, the
/// buttons climb).
#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
fn gather_flight(
    (keys, buttons, way): InputParams<'_>,
    mut scroll: ScrollParams,
    (pads, bindings): (
        Query<(Entity, &Gamepad)>,
        Option<Res<crate::bindings::ActiveBindings>>,
    ),
    context: Option<Res<InputContext>>,
    (settings, layout, status): (Res<FlightSettings>, Res<FlightLayout>, Res<GodStatus>),
    (touches, windows, mut flight_touch): TouchParams,
    (time, world_feel): (Res<Time>, Option<Res<ocw_render::camera::CameraFeel>>),
    mut frame: ResMut<FlightFrame>,
    mut trigger_rest: Local<TriggerRest>,
) {
    let world_feel = world_feel.as_deref();
    let mut out = FlightFrame::default();
    if !status.active && !status.asking {
        scroll.skip();
        frame.set_if_neq(out);
        return;
    }
    let now = time.elapsed_secs_f64();
    let dt = time.delta_secs_f64();
    let riding_keys = ocw_render::menu::ride_input(context);
    trigger_rest.retain(|e, _| pads.contains(*e));
    let pad_list: Vec<PadFlight> = if riding_keys {
        pads.iter()
            .map(|(e, p)| pad_flight(p, trigger_rest.entry(e).or_default()))
            .collect()
    } else {
        Vec::new()
    };
    if riding_keys && let Some(k) = keys.as_deref() {
        out.input = input::flight_input(&flight_keys(k, &layout.0), &pad_list);
    }
    // Touch (spec §3.2.2): the left half steers, the right half looks, the
    // buttons climb.
    let fingers: Vec<touch::Finger> = match touches.as_deref() {
        Some(t) if riding_keys => t
            .iter()
            .map(|f| touch::Finger {
                id: f.id(),
                pos: f.position(),
                start: f.start_position(),
                prev: f.previous_position(),
            })
            .collect(),
        _ => Vec::new(),
    };
    if !fingers.is_empty() {
        flight_touch.last_s = Some(now);
    }
    let (size, scale) = windows
        .single()
        .map_or((Vec2::new(1280.0, 720.0), 1.0), |w| {
            (
                Vec2::new(w.width(), w.height()),
                // winit's own factor: its pixels are the device's.
                w.resolution.base_scale_factor(),
            )
        });
    let by_touch = touch::touch_flight(&fingers, size, settings.invert_y);
    let i = &mut out.input;
    i.forward = (i.forward + by_touch.input.forward).clamp(-1.0, 1.0);
    i.side = (i.side + by_touch.input.side).clamp(-1.0, 1.0);
    i.climb = (i.climb + by_touch.input.climb).clamp(-1.0, 1.0);
    // The shared stick feel (spec 3.2.6 C5); invert Y from the flight
    // settings (`god.invert`, the same `controls.invert_y`).
    let feel = ocw_client::camera_stick::Feel {
        invert_y: settings.invert_y,
        sensitivity: world_feel.map_or(1.0, |f| f.settings.feel.sensitivity),
    };
    // Two fingers on a touchpad look like the mouse; the wheel and a pinch
    // scale the speed.
    let ctrl = keys
        .as_deref()
        .is_some_and(|k| k.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]));
    let (swipe, steps) = if riding_keys {
        scroll.read(&settings, ctrl, scale, now)
    } else {
        scroll.skip();
        ((0.0, 0.0), 0.0)
    };
    // The look keys are one more right stick.
    let mut sticks = pad_list;
    if riding_keys && let Some(k) = keys.as_deref() {
        let (right_x, right_y) = look_keys(k, bindings.as_deref());
        sticks.push(PadFlight {
            right_x,
            right_y,
            ..Default::default()
        });
    }
    let moved = (way.0.x + swipe.0, way.0.y + swipe.1);
    let mut look = input::look_delta_feel(moved, &sticks, &feel, dt);
    look.0 += by_touch.look.0;
    look.1 += by_touch.look.1;
    out.look = look;
    // L or the middle mouse button: look ahead again (plane).
    out.recentre = riding_keys
        && (keys
            .as_deref()
            .is_some_and(|k| k.just_pressed(KeyCode::KeyL))
            || buttons
                .as_deref()
                .is_some_and(|b| b.just_pressed(MouseButton::Middle)));
    out.wheel = steps + by_touch.wheel;
    frame.set_if_neq(out);
}

/// The flight, each frame: the frame's input ([`FlightFrame`]) or the
/// cruise, the step over the terrain and the buildings, the landing spot
/// (4 times a second), the poses to the server.
fn fly(world: &mut World) {
    let now = crate::now(world);
    let dt = world
        .get_resource::<Time>()
        .map_or(0.0, |t| t.delta_secs_f64());
    let settings = *world.resource::<FlightSettings>();
    let cruise = world.resource::<Cruise>().0;
    let frame = *world.resource::<FlightFrame>();
    let last_spot = world.resource::<LandingTimer>().0;
    // Terrain and buildings (the camera's obstacles) and the tree crowns
    // (only the flight's: the camera sees through trees); cheap clones
    // (shared functions), so the client can be borrowed mutably below.
    let ground = world.get_resource::<ocw_render::Ground>().cloned();
    let obstacles = world
        .get_resource::<ocw_render::camera::CameraObstacles>()
        .cloned()
        .unwrap_or_default();
    let trees = world
        .get_resource::<ocw_render::flight_world::FlightObstacles>()
        .cloned();
    let bounds = flight_bounds(
        world.get_resource::<ocw_render::package::PackageWorld>(),
        world
            .get_resource::<ocw_render::far_view::FarViewMeshes>()
            .and_then(|f| f.extent().0),
        world.get_resource::<RideView>(),
    );
    // The flight is in the session's metres, the world drawn in the ride
    // frame's (spec 4.7.5 E3 part 2): asked through the frame.
    let to_view = world
        .get_resource::<ocw_render::drawn::DrawnFrame>()
        .map(|d| d.from_session())
        .filter(|f| !f.is_identity());
    let bounds = match (bounds, to_view) {
        (Some(b), Some(f)) => Some(session_bounds(b, &f.inverse())),
        (b, _) => b,
    };
    let surface = |x: f64, z: f64| {
        let [x, z] = to_view.map_or([x, z], |f| f.apply([x, z]));
        let solid = ocw_render::camera::solid_height(ground.as_ref(), &obstacles, x, z);
        let tree = trees.as_ref().and_then(|t| t.0.top_at(x, z));
        match (solid, tree) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    };
    let mut lines = Vec::new();
    let mut spot_at = last_spot;
    let (msg, status, off) = {
        let Some(mut c) = crate::client_mut(world) else {
            return;
        };
        c.god_mut().set_model(settings.model);
        if let Some(e) = c.take_god_notice() {
            lines.push(match e {
                self::state::GodEvent::Landed => "unicorn mode ended by the server".into(),
                other => format!("{other:?}"),
            });
        }
        let mut msg = None;
        if c.god().active() || matches!(c.god().phase(), Phase::Asking(_)) {
            if frame.recentre {
                c.god_mut().recentre_look();
            }
            let mut flight = frame.input;
            let mut look = frame.look;
            if let Some((fw, climb, turn)) = cruise
                && flight == FlightInput::default()
            {
                flight = cruise_input(c.god().flight(), fw, climb, turn);
                if settings.model == FlightModel::Hover {
                    look.0 += turn * dt;
                }
            }
            if let Some(self::state::GodEvent::Refused(why)) =
                c.god_mut()
                    .step(&flight, look, frame.wheel, dt, now, &surface, bounds)
            {
                lines.push(format!("unicorn mode: {why}"));
            }
            if c.god().flying() && now - last_spot >= 0.25 {
                spot_at = now;
                let p = c.god().flight().pos;
                let yaw = c.god().flight().yaw;
                let spot = c.landing(p[0], p[2], yaw);
                c.god_mut().set_landing_at(spot);
            }
            msg = c.god_mut().pose_message(now);
        }
        let off = LookOff::of(c.god().flight(), settings.invert_y);
        (msg, GodStatus::of(&c), off)
    };
    *world.resource_mut::<LookOff>() = off;
    world.resource_mut::<LandingTimer>().0 = spot_at;
    if frame.look != (0.0, 0.0) {
        // The rider looks around: the camera shows it in every direction.
        drop_orbit(world);
    }
    set_status(world, status);
    for l in lines {
        print(world, l);
    }
    if let Some(m) = msg {
        crate::send(world, m);
    }
}

/// The flight input of `god.cruise FORWARD CLIMB TURN` (scenes, videos).
/// Plane: FORWARD sets the throttle, TURN (rad/s, positive = left) banks
/// as far as that turn needs at the speed now; hover: FORWARD moves, the
/// caller turns the view.
pub fn cruise_input(f: &ocw_sim::god::Flight, fw: f64, climb: f64, turn: f64) -> FlightInput {
    use ocw_sim::god;
    match f.model {
        FlightModel::Plane => FlightInput {
            set_throttle: Some(fw.abs().clamp(god::MIN_THROTTLE, 1.0)),
            side: god::bank_for_turn(turn, f.horizontal_speed()) / god::MAX_BANK,
            climb,
            ..Default::default()
        },
        FlightModel::Hover => FlightInput {
            forward: fw,
            climb,
            ..Default::default()
        },
    }
}

/// The flight and the unicorns for the renderer.
fn update_view(world: &mut World) {
    let now = crate::now(world);
    let touch = *world.resource::<FlightTouch>();
    let Some(c) = crate::client(world) else {
        return;
    };
    let unicorns = c.unicorns(now);
    let active = c.god().active();
    let g = c.god();
    let flight = g.unicorn(now).map(|u| {
        let f = g.flight();
        ocw_render::FlightView {
            pos: u.pose.pos,
            yaw: if u.leaving { u.pose.yaw } else { f.view_yaw() },
            pitch: if u.leaving {
                f.view_pitch().min(-0.15)
            } else {
                f.view_pitch()
            },
            roll: if u.leaving { 0.0 } else { f.camera_roll() },
            speed_mps: u.pose.speed,
            height_m: g.height_m(),
            scale: f.scale,
            first_person: g.first_person(),
            landing: g.landing(),
            landing_kind: g.landing_kind(),
            leaving: u.leaving,
            keys: keys_line(
                match f.model {
                    FlightModel::Plane => KEYS,
                    FlightModel::Hover => KEYS_HOVER,
                },
                world.get_resource::<crate::bindings::ActiveBindings>(),
            ),
            rider: crate::power_keys::rider_power_text(c),
            velocity: if u.leaving {
                [0.0, 0.0]
            } else {
                [f.vel[0], f.vel[2]]
            },
            touch: touch::overlay_shown(touch.last_s, now),
            ..Default::default()
        }
    });
    // Into the drawn metres (spec 4.7.5 E3 part 2).
    let (mut unicorns, mut flight) = (unicorns, flight);
    if let Some(d) = world.get_resource::<ocw_render::drawn::DrawnFrame>() {
        d.map(&mut unicorns);
        d.map(&mut flight);
    }
    let Some(mut view) = world.get_resource_mut::<RideView>() else {
        return;
    };
    view.unicorns = unicorns;
    if active {
        // No junction overlay over the flight (the road below is frozen).
        view.junction = None;
    }
    view.flight = flight;
}

/// The rider list of the session (console `ride.riders`): one line per
/// rider, the own one marked, who flies in god mode marked too (spec §14
/// Phase 13E: a host sees who is in god mode).
pub fn rider_list(view: &RideView) -> Vec<String> {
    if view.riders.is_empty() {
        return vec!["no riders yet".into()];
    }
    let flying = view.unicorns.len();
    let mut out = vec![format!(
        "{} riders, {flying} in {}",
        view.riders.len(),
        MENU_NAME.to_lowercase()
    )];
    for r in &view.riders {
        let god = view.unicorns.iter().any(|u| u.id == r.id);
        out.push(format!(
            "{:>4}  {}{}{}",
            r.id.0,
            r.name,
            if r.is_local { " (you)" } else { "" },
            if god { "  - flying (unicorn mode)" } else { "" }
        ));
    }
    out
}

fn on_off(m: &clap::ArgMatches) -> bool {
    m.get_one::<String>("state").is_none_or(|s| s == "on")
}

/// The `god status` line.
fn status_line(c: &ClientCore) -> String {
    let g = c.god();
    let f = g.flight();
    match g.phase() {
        Phase::Riding => format!(
            "riding ({})",
            if c.may_use_god() {
                "G enters unicorn mode"
            } else {
                "unicorn mode is not allowed here"
            }
        ),
        Phase::Asking(_) => "asking the server ...".into(),
        Phase::Flying { .. } => format!(
            "flying ({}) at x {:.0} z {:.0}, {:.0} m ({:.0} m above ground), {:.0} m/s, scale x{:.2}{}",
            g.model().name(),
            f.pos[0],
            f.pos[2],
            f.pos[1],
            g.height_m(),
            f.speed(),
            f.scale,
            g.landing()
                .map(|l| format!(", lands at x {:.0} z {:.0}", l[0], l[2]))
                .unwrap_or_default()
        ),
        Phase::Leaving { .. } => "landing ...".into(),
    }
}

fn register_commands(app: &mut App) {
    let state = || {
        Arg::new("state")
            .value_parser(["on", "off"])
            .default_value("on")
    };
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("god")
            .about("Unicorn mode: fly over the world as a unicorn (G; Shift+G flies back)")
            .arg(
                Arg::new("action")
                    .value_parser(["on", "off", "toggle", "back", "status"])
                    .default_value("toggle"),
            ),
        |world, m| {
            let what = match m.get_one::<String>("action").map(String::as_str) {
                Some("on") => Ask::On,
                Some("off") => Ask::Off,
                Some("back") => Ask::Back,
                Some("status") => {
                    let c = crate::client(world).ok_or("not riding")?;
                    return Ok(status_line(c));
                }
                _ => Ask::Toggle,
            };
            send_ask(world, what)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("god.pose")
            .about("Unicorn mode: move the unicorn to x z (local metres; 'here' keeps the current one), HEIGHT m above the ground, looking along YAW (deg, 0 = north, 90 = east; 'here' keeps it) and PITCH (deg, up)")
            .arg(Arg::new("x").required(true).allow_negative_numbers(true))
            .arg(Arg::new("z").required(true).allow_negative_numbers(true))
            .arg(Arg::new("height").required(true).value_parser(value_parser!(f64)))
            .arg(Arg::new("yaw").allow_negative_numbers(true))
            .arg(Arg::new("pitch").allow_negative_numbers(true).value_parser(value_parser!(f64))),
        |world, m| {
            let here = crate::client(world).ok_or("not riding")?.god().flight().pos;
            let coord = |name: &str, current: f64| -> Result<f64, String> {
                match m.get_one::<String>(name).map(String::as_str) {
                    Some("here") | None => Ok(current),
                    Some(v) => v.parse().map_err(|_| format!("{name}: a number or 'here', not {v:?}")),
                }
            };
            let x = coord("x", here[0])?;
            let z = coord("z", here[2])?;
            let h = *m.get_one::<f64>("height").expect("required");
            // Compass heading → the flight's yaw (counter-clockwise from north).
            let yaw = match m.get_one::<String>("yaw").map(String::as_str) {
                None | Some("here") => None,
                Some(v) => Some(
                    -v.parse::<f64>()
                        .map_err(|_| format!("yaw: degrees or 'here', not {v:?}"))?
                        .to_radians(),
                ),
            };
            let pitch = m.get_one::<f64>("pitch").map(|d| d.to_radians());
            let ground = world
                .get_resource::<ocw_render::Ground>()
                .and_then(|g| (g.0)(x, z))
                .unwrap_or(0.0);
            let y = ground + h.max(ocw_sim::god::CLEARANCE_M);
            let moved = crate::client_mut(world)
                .is_some_and(|mut c| c.god_mut().teleport([x, y, z], yaw, pitch));
            if moved {
                Ok(format!("unicorn at x {x:.0} z {z:.0}, {y:.0} m"))
            } else {
                Err("not flying (god on first)".into())
            }
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("god.cruise")
            .about("Unicorn mode: fly by itself (scenes, videos) – FORWARD (plane: the throttle 0 … 1; hover: -1 … 1) and CLIMB (-1 … 1), TURN (deg/s, positive = left; the plane banks into it); 'god.cruise 0' stops")
            .arg(Arg::new("forward").required(true).allow_negative_numbers(true).value_parser(value_parser!(f64)))
            .arg(Arg::new("climb").allow_negative_numbers(true).value_parser(value_parser!(f64)))
            .arg(Arg::new("turn").allow_negative_numbers(true).value_parser(value_parser!(f64))),
        |world, m| {
            let fw = m.get_one::<f64>("forward").copied().unwrap_or(0.0).clamp(-1.0, 1.0);
            let climb = m.get_one::<f64>("climb").copied().unwrap_or(0.0).clamp(-1.0, 1.0);
            let turn = m.get_one::<f64>("turn").copied().unwrap_or(0.0).to_radians();
            let on = fw != 0.0 || climb != 0.0 || turn != 0.0;
            world.resource_mut::<Cruise>().0 = on.then_some((fw, climb, turn));
            Ok(if on { "cruising".into() } else { "cruise off".into() })
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("god.view")
            .about("Unicorn mode: the flight camera behind the unicorn, or first-person from its head (C)")
            .arg(Arg::new("view").value_parser(["flight", "first"]).required(true)),
        |world, m| {
            let first = m.get_one::<String>("view").is_some_and(|v| v == "first");
            let mut c = crate::client_mut(world).ok_or("not riding")?;
            if c.god().first_person() != first {
                c.god_mut().toggle_first_person();
            }
            Ok(format!("unicorn mode view: {}", if first { "first-person" } else { "flight" }))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("god.trail")
            .about("Unicorn mode: the rainbow trail behind the unicorns (Settings → Display → Effects)")
            .arg(state()),
        |world, m| {
            let on = on_off(m);
            world.insert_resource(ocw_render::unicorn::UnicornTrail(on));
            Ok(format!("unicorn trail {}", if on { "on" } else { "off" }))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.riders")
            .about("The riders of this ride, and who of them flies in unicorn mode"),
        |world, _| {
            let view = world.get_resource::<RideView>().ok_or("not riding")?;
            Ok(rider_list(view).join("\n"))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("god.flight")
            .about("Unicorn mode: fly like a plane (always forward; arrows: throttle and bank) or hover (arrows: move, mouse: turn) – Settings → Controls")
            .arg(Arg::new("model").value_parser(["plane", "hover"])),
        |world, m| {
            let mut s = world.resource_mut::<FlightSettings>();
            if let Some(model) = m
                .get_one::<String>("model")
                .and_then(|v| FlightModel::parse(v))
            {
                s.model = model;
            }
            Ok(format!("unicorn mode flight: {}", s.model.name()))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("god.invert")
            .about("Unicorn mode: invert the mouse's up / down look (Settings → Controls)")
            .arg(state()),
        |world, m| {
            let on = on_off(m);
            world.resource_mut::<FlightSettings>().invert_y = on;
            Ok(format!("invert Y {}", if on { "on" } else { "off" }))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("god.touchpad")
            .about("Unicorn mode: two fingers on a touchpad turn the view – auto (what looks like a touchpad), on (every wheel too) or off (Settings → Controls)")
            .arg(Arg::new("look").value_parser(TouchpadLook::CHOICES)),
        |world, m| {
            let mut s = world.resource_mut::<FlightSettings>();
            if let Some(l) = m
                .get_one::<String>("look")
                .and_then(|v| TouchpadLook::parse(v))
            {
                s.touchpad = l;
            }
            Ok(format!("touchpad look: {}", s.touchpad.name()))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("god.touchpad_reverse")
            .about("Unicorn mode: the touchpad's look the other way round, for a system with natural scrolling off (Settings → Controls)")
            .arg(state()),
        |world, m| {
            let on = on_off(m);
            world.resource_mut::<FlightSettings>().touchpad_reverse = on;
            Ok(format!("touchpad look reversed: {}", if on { "on" } else { "off" }))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("god.scroll")
            .about("Unicorn mode: scroll with two fingers as a touchpad does (scenes, videos) – X (right) and Y (down) in pixels per second for SECONDS (default 1)")
            .arg(Arg::new("x").required(true).allow_negative_numbers(true).value_parser(value_parser!(f32)))
            .arg(Arg::new("y").required(true).allow_negative_numbers(true).value_parser(value_parser!(f32)))
            .arg(Arg::new("seconds").value_parser(value_parser!(f64))),
        |world, m| {
            let x = *m.get_one::<f32>("x").expect("required");
            let y = *m.get_one::<f32>("y").expect("required");
            let s = m.get_one::<f64>("seconds").copied().unwrap_or(1.0);
            world.resource_mut::<ScrollFeed>().0 = (s > 0.0).then_some((x, y, s));
            Ok(format!("scrolling {x:.0}, {y:.0} px/s for {s:.1} s"))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("god.pointer")
            .about("Unicorn mode: move the mouse pointer over the window (scenes, videos) – X (right) and Y (down) in pixels per second for SECONDS (default 1)")
            .arg(Arg::new("x").required(true).allow_negative_numbers(true).value_parser(value_parser!(f32)))
            .arg(Arg::new("y").required(true).allow_negative_numbers(true).value_parser(value_parser!(f32)))
            .arg(Arg::new("seconds").value_parser(value_parser!(f64))),
        |world, m| {
            let x = *m.get_one::<f32>("x").expect("required");
            let y = *m.get_one::<f32>("y").expect("required");
            let s = m.get_one::<f64>("seconds").copied().unwrap_or(1.0);
            world.resource_mut::<PointerFeed>().way = (s > 0.0).then_some((Vec2::new(x, y), s));
            Ok(format!("moving the pointer {x:.0}, {y:.0} px/s for {s:.1} s"))
        },
    ));
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::time::TimeUpdateStrategy;
    use bevy::window::{CursorGrabMode, CursorOptions};
    use ocw_render::console::ConsoleCorePlugin;
    use ocw_server::local::FrameServer;
    use ocw_world::Route;

    use super::*;

    /// A streamed world's set covers only the tiles loaded so far; the
    /// unicorn may fly over the far view around it (spec 4.7.4 S-3b: the
    /// browser's `far.goto` to the Feldberg was held at the loaded area's
    /// edge, 13 km away).
    #[test]
    fn the_unicorn_flies_over_the_far_view() {
        let loaded = ([-500.0, -500.0], [1500.0, 2500.0]);
        let b = with_far_view(loaded, Some([-30_000.0, -40_000.0, 30_000.0, 20_000.0])).unwrap();
        assert_eq!(
            (b.min, b.max),
            ([-30_000.0, -40_000.0], [30_000.0, 20_000.0])
        );
        let b = with_far_view(loaded, None).unwrap();
        assert_eq!((b.min, b.max), loaded);
        // Nothing loaded yet: the far view alone.
        let empty = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        let b = with_far_view(empty, Some([0.0, 0.0, 4000.0, 4000.0])).unwrap();
        assert_eq!((b.min, b.max), ([0.0, 0.0], [4000.0, 4000.0]));
        assert!(with_far_view(empty, None).is_none());
    }

    #[test]
    fn the_rider_list_shows_who_flies() {
        let mut v = RideView::new(Route::test_loop());
        assert_eq!(rider_list(&v), vec!["no riders yet".to_string()]);
        let rider = |id: u32, name: &str, local: bool| ocw_render::RiderView {
            id: ocw_core::RiderId(id),
            name: name.into(),
            state: Default::default(),
            power_w: 0.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: local,
            bike: Default::default(),
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        };
        v.riders = vec![rider(1, "Host", true), rider(2, "Ada", false)];
        v.unicorns.push(ocw_render::UnicornView {
            id: ocw_core::RiderId(2),
            name: "Ada".into(),
            is_local: false,
            pos: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            speed_mps: 0.0,
            climb_mps: 0.0,
            turn_rate: 0.0,
            accel: 0.0,
            age_s: 1.0,
            landing: false,
            colour: ocw_core::Rgb(0),
        });
        let l = rider_list(&v);
        assert_eq!(l[0], "2 riders, 1 in unicorn mode");
        assert!(l[1].ends_with("Host (you)"), "{}", l[1]);
        assert!(l[2].ends_with("Ada  - flying (unicorn mode)"), "{}", l[2]);
    }

    /// A ride on the in-memory local server (the browser's `FrameServer`),
    /// reached through [`crate::RideAccess`] as the apps do.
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

    fn app() -> App {
        let route = Route::test_loop();
        let client = ClientCore::new(route.clone(), "Uni", Default::default());
        let mut server = FrameServer::new(route.clone(), 0, 0.0);
        server.send(&client.hello());
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                20,
            )))
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<AccumulatedMouseMotion>()
            .insert_resource(crate::UiPlatform(crate::Platform::Browser))
            .insert_resource(RideView::new(route))
            .insert_resource(Ride { client, server })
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
                GodPlugin,
            ));
        app.world_mut().resource_mut::<ConsoleState>().permission = Permission::Dev;
        app
    }

    fn client(app: &App) -> &ClientCore {
        &app.world().resource::<Ride>().client
    }

    fn run(app: &mut App, line: &str) -> Vec<String> {
        app.world_mut().resource_mut::<ConsoleState>().queue(line);
        app.update();
        app.world().resource::<ConsoleState>().log().to_vec()
    }

    fn update_until(app: &mut App, done: impl Fn(&ClientCore) -> bool) -> bool {
        for _ in 0..400 {
            app.update();
            if done(client(app)) {
                return true;
            }
        }
        false
    }

    fn frames(app: &mut App, n: usize) {
        for _ in 0..n {
            app.update();
        }
    }

    /// A key as the browser's `KeyboardEvent` arrives: its position
    /// (`code`) and what it types (`key`).
    fn key(app: &mut App, code: KeyCode, typed: &str, down: bool) {
        app.world_mut().write_message(KeyboardInput {
            key_code: code,
            logical_key: bevy::input::keyboard::Key::Character(typed.into()),
            state: if down {
                bevy::input::ButtonState::Pressed
            } else {
                bevy::input::ButtonState::Released
            },
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        if down {
            keys.press(code);
        } else {
            keys.release(code);
        }
    }

    fn tap(app: &mut App, code: KeyCode) {
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(code);
        app.update();
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.release(code);
        keys.clear();
        app.update();
    }

    /// Unicorn mode through the shared plugin over a ride reached by
    /// `RideAccess` (the browser's setup, spec §14 Phase 13 G5): G enters, the
    /// plus key climbs (by what it types), the inspection's panel, a pin,
    /// Esc opens the menu at once, G lands.
    #[test]
    fn unicorn_mode_flies_inspects_and_lands_through_ride_access() {
        let mut app = app();
        assert!(update_until(&mut app, |c| c.rider_id().is_some()));
        frames(&mut app, 10);
        assert!(not_flying_now(&app));
        tap(&mut app, KeyCode::KeyG);
        assert!(
            update_until(&mut app, |c| c.god().flying()),
            "{:?}",
            client(&app).god().phase()
        );
        app.update();
        assert!(app.world().resource::<GodStatus>().flying);
        assert!(!not_flying_now(&app));
        let view = app.world().resource::<RideView>();
        assert!(view.flight.is_some());
        assert_eq!(view.unicorns.len(), 1);
        // + climbs: the US `=` key typing "+" (with Shift: also a boost).
        let y0 = client(&app).god().flight().pos[1];
        key(&mut app, KeyCode::Equal, "+", true);
        frames(&mut app, 60);
        key(&mut app, KeyCode::Equal, "+", false);
        app.update();
        let y1 = client(&app).god().flight().pos[1];
        assert!(y1 > y0 + 2.0, "+ climbs: {y0} → {y1}");
        // − descends (the German `-`, the US `/` position).
        key(&mut app, KeyCode::Slash, "-", true);
        frames(&mut app, 60);
        key(&mut app, KeyCode::Slash, "-", false);
        app.update();
        let y2 = client(&app).god().flight().pos[1];
        assert!(y2 < y1 - 1.0, "- descends: {y1} → {y2}");
        // G3: the panel with what the middle of the view points at; a pin.
        frames(&mut app, 15);
        let f = app.world().resource::<RideView>().flight.clone().unwrap();
        assert!(
            f.panel.iter().any(|l| l.starts_with("Position x")),
            "{:?}",
            f.panel
        );
        assert!(
            f.panel.iter().any(|l| l.contains("middle of the view")),
            "{:?}",
            f.panel
        );
        let out = run(&mut app, "god.pin");
        assert!(out.iter().any(|l| l.contains("pin 1 put")), "{out:?}");
        app.update();
        assert_eq!(app.world().resource::<RideView>().pins.len(), 1);
        tap(&mut app, KeyCode::KeyI);
        frames(&mut app, 2);
        let f = app.world().resource::<RideView>().flight.clone().unwrap();
        assert!(f.panel.is_empty(), "I hides it");
        tap(&mut app, KeyCode::KeyI);
        // The first Esc opens the menu (World → Unicorn mode).
        tap(&mut app, KeyCode::Escape);
        assert!(app.world().resource::<ocw_render::menu::MenuView>().open);
        run(&mut app, "menu close");
        frames(&mut app, 2);
        // G lands on the route below.
        tap(&mut app, KeyCode::KeyG);
        assert!(
            update_until(&mut app, |c| c.god().phase() == Phase::Riding),
            "{:?}",
            client(&app).god().phase()
        );
        frames(&mut app, 2);
        assert!(app.world().resource::<RideView>().flight.is_none());
        let out = run(&mut app, "god status");
        assert!(out.iter().any(|l| l.starts_with("riding")), "{out:?}");
        // The test's view has no riders (the apps fill them).
        let out = run(&mut app, "ride.riders");
        assert!(out.iter().any(|l| l.contains("no riders yet")), "{out:?}");
    }

    fn not_flying_now(app: &App) -> bool {
        not_flying(app.world())
    }

    /// The flight settings apply in the browser too (spec §14 Phase 13 G5:
    /// the platform filter no longer hides them).
    #[test]
    fn the_flight_settings_apply_through_their_commands() {
        let mut app = app();
        app.update();
        run(&mut app, "set controls.invert_y on");
        run(&mut app, "set controls.god_flight hover");
        app.update();
        let s = *app.world().resource::<FlightSettings>();
        assert!(s.invert_y);
        assert_eq!(s.model, FlightModel::Hover);
        run(&mut app, "set display.unicorn_trail off");
        app.update();
        assert_eq!(
            app.world()
                .get_resource::<ocw_render::unicorn::UnicornTrail>()
                .map(|t| t.0),
            Some(false)
        );
    }

    /// Rides, presses G and waits for the flight.
    fn flying_app() -> App {
        let mut app = app();
        assert!(update_until(&mut app, |c| c.rider_id().is_some()));
        frames(&mut app, 10);
        tap(&mut app, KeyCode::KeyG);
        assert!(update_until(&mut app, |c| c.god().flying()));
        // The take-off's transformation is over.
        frames(&mut app, 60);
        app
    }

    /// One frame with a scroll event as winit sends it.
    fn scroll(app: &mut App, unit: MouseScrollUnit, x: f32, y: f32) {
        app.world_mut().write_message(MouseWheel {
            unit,
            x,
            y,
            window: Entity::PLACEHOLDER,
            phase: TouchPhase::Moved,
        });
        app.update();
    }

    /// The drawn view's direction and the speed factor.
    fn drawn(app: &App) -> (f64, f64, f64) {
        let f = app.world().resource::<RideView>().flight.clone();
        let f = f.expect("flying");
        (f.yaw, f.pitch, f.scale)
    }

    /// What the view turned by (yaw, pitch) and the factor of the speed
    /// scale from `a` to `b`.
    fn turned(a: (f64, f64, f64), b: (f64, f64, f64)) -> (f64, f64, f64) {
        let tau = std::f64::consts::TAU;
        let yaw = (b.0 - a.0 + tau / 2.0).rem_euclid(tau) - tau / 2.0;
        (yaw, b.1 - a.1, b.2 / a.2)
    }

    /// The user's report of 2026-12-24 ("whats not working for me is to
    /// move the camera freely around with a touchpad"): two fingers on a
    /// touchpad turn the drawn view – also while flight keys are held –, by
    /// the mouse's numbers; the speed stays.
    #[test]
    fn two_fingers_on_a_touchpad_turn_the_view() {
        let mut app = flying_app();
        for (case, held) in [
            ("cruising", None),
            ("climbing", Some(KeyCode::NumpadAdd)),
            ("boosting", Some(KeyCode::ShiftLeft)),
        ] {
            if let Some(k) = held {
                app.world_mut()
                    .resource_mut::<ButtonInput<KeyCode>>()
                    .press(k);
            }
            run(&mut app, "god.view flight");
            let a = drawn(&app);
            for _ in 0..10 {
                scroll(&mut app, MouseScrollUnit::Pixel, 8.0, -3.5);
            }
            let (yaw, pitch, scale) = turned(a, drawn(&app));
            assert!(
                (yaw + 80.0 * input::LOOK_RAD_PER_PX).abs() < 0.01,
                "{case}: {yaw}"
            );
            // The climb lifts the nose, and the view a little with it.
            let up = 35.0 * input::LOOK_RAD_PER_PX;
            assert!(pitch > up - 0.01 && pitch < up + 0.15, "{case}: {pitch}");
            assert_eq!(scale, 1.0, "{case}");
            if let Some(k) = held {
                app.world_mut()
                    .resource_mut::<ButtonInput<KeyCode>>()
                    .release(k);
            }
            // Ahead again.
            tap(&mut app, KeyCode::KeyL);
            frames(&mut app, 200);
        }
        // Invert Y and the reverse setting.
        run(&mut app, "set controls.invert_y on");
        let a = drawn(&app);
        scroll(&mut app, MouseScrollUnit::Pixel, 20.0, -20.0);
        let (yaw, pitch, _) = turned(a, drawn(&app));
        assert!(yaw < -0.05 && pitch < -0.05, "{yaw} {pitch}");
        run(&mut app, "set controls.invert_y off");
        run(&mut app, "set controls.touchpad_reverse on");
        let a = drawn(&app);
        scroll(&mut app, MouseScrollUnit::Pixel, 20.0, -20.0);
        let (yaw, pitch, _) = turned(a, drawn(&app));
        assert!(yaw > 0.05 && pitch < -0.05, "{yaw} {pitch}");
    }

    /// A mouse wheel still scales the speed and never turns the view;
    /// pinching and Ctrl + two fingers do what it did; the setting decides
    /// for a device that is taken for the other.
    #[test]
    fn the_wheel_and_a_pinch_change_the_speed_and_do_not_turn() {
        let mut app = flying_app();
        let step = ocw_sim::god::SCALE_STEP;
        // (The flight levels out a hair meanwhile.)
        let still = |t: (f64, f64, f64)| t.0.abs() < 1e-3 && t.1.abs() < 1e-3;
        let a = drawn(&app);
        scroll(&mut app, MouseScrollUnit::Line, 0.0, 1.0);
        let t = turned(a, drawn(&app));
        assert!(still(t) && (t.2 - step).abs() < 1e-9, "{t:?}");
        // The browser's wheel: pixels, told by the page.
        let source = |app: &mut App, note| app.world_mut().insert_resource(WheelSource(note));
        source(
            &mut app,
            Some(touchpad::browser_note(
                [0.0, -120.0],
                [0.0, 120.0],
                true,
                false,
            )),
        );
        let a = drawn(&app);
        scroll(&mut app, MouseScrollUnit::Pixel, 0.0, 120.0);
        let t = turned(a, drawn(&app));
        assert!(still(t) && (t.2 - step.powi(3)).abs() < 1e-9, "{t:?}");
        // … its touchpad, and its pinch.
        source(
            &mut app,
            Some(touchpad::browser_note(
                [-9.0, 0.0],
                [27.0, 0.0],
                true,
                false,
            )),
        );
        let a = drawn(&app);
        scroll(&mut app, MouseScrollUnit::Pixel, 9.0, 0.0);
        let t = turned(a, drawn(&app));
        assert!(t.0 < -0.03 && t.2 == 1.0, "{t:?}");
        source(
            &mut app,
            Some(touchpad::browser_note([0.0, 6.0], [0.0, -18.0], true, true)),
        );
        let a = drawn(&app);
        scroll(&mut app, MouseScrollUnit::Pixel, 0.0, -6.0);
        assert!(drawn(&app).2 < a.2, "pinched: slower");
        source(&mut app, None);
        // macOS' pinch.
        let a = drawn(&app);
        app.world_mut().write_message(PinchGesture(0.5));
        app.update();
        let t = turned(a, drawn(&app));
        assert!((t.2 - 1.5).abs() < 1e-6, "{t:?}");
        // Ctrl + two fingers.
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ControlLeft);
        let a = drawn(&app);
        scroll(&mut app, MouseScrollUnit::Pixel, 0.0, -80.0);
        let t = turned(a, drawn(&app));
        assert!((t.2 - step.powi(-2)).abs() < 1e-6, "{t:?}");
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .release(KeyCode::ControlLeft);
        // Off: a touchpad is a wheel; on: a wheel looks.
        frames(&mut app, 200);
        run(&mut app, "set controls.touchpad_look off");
        let a = drawn(&app);
        scroll(&mut app, MouseScrollUnit::Pixel, 0.0, 40.0);
        let t = turned(a, drawn(&app));
        assert!(still(t) && t.2 > 1.0, "{t:?}");
        run(&mut app, "set controls.touchpad_look on");
        let a = drawn(&app);
        scroll(&mut app, MouseScrollUnit::Line, 0.0, 1.0);
        let t = turned(a, drawn(&app));
        assert!(t.1 < -0.01 && t.2 == 1.0, "{t:?}");
    }

    /// The look keys (A / D, F / X) turn the view while the arrows and + fly
    /// – what a touchpad blocked while typing cannot do –, at the right
    /// stick's speed, also with Ctrl held (precise).
    #[test]
    fn the_look_keys_turn_the_view_while_flying() {
        let mut app = flying_app();
        let press = |app: &mut App, k: KeyCode, down: bool| {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            if down { keys.press(k) } else { keys.release(k) }
        };
        for (held, k, yaw_sign, pitch_sign) in [
            (KeyCode::ShiftLeft, KeyCode::KeyA, 1.0, 0.0),
            (KeyCode::ShiftLeft, KeyCode::KeyD, -1.0, 0.0),
            (KeyCode::ControlLeft, KeyCode::KeyF, 0.0, 1.0),
            (KeyCode::ControlLeft, KeyCode::KeyX, 0.0, -1.0),
        ] {
            press(&mut app, held, true);
            let a = drawn(&app);
            press(&mut app, k, true);
            frames(&mut app, 10);
            press(&mut app, k, false);
            let (yaw, pitch, scale) = turned(a, drawn(&app));
            let full = input::PAD_LOOK_RAD_S * 0.2;
            assert!((yaw - yaw_sign * full).abs() < 0.02, "{k:?}: {yaw}");
            assert!((pitch - pitch_sign * full).abs() < 0.02, "{k:?}: {pitch}");
            assert_eq!(scale, 1.0);
            press(&mut app, held, false);
        }
        // Bound to an action that works in flight: that action's only.
        let mut b = crate::bindings::ActiveBindings::default();
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyX);
        assert_eq!(look_keys(&keys, Some(&b)), (0.0, -1.0));
        b.0.set(
            ocw_client::bindings::Action::Photo,
            ocw_client::bindings::Device::Key,
            "X",
        );
        assert_eq!(look_keys(&keys, Some(&b)), (0.0, 0.0));
    }

    /// The ride with the app's camera and a window, `before` on the road
    /// ("" or a console line; "wheel": a notch of the mouse wheel zooms
    /// the chase camera), then in flight.
    fn flying_with_camera(platform: crate::Platform, before: &str) -> (App, Entity) {
        use bevy::input::mouse::AccumulatedMouseScroll;
        let mut app = app();
        app.insert_resource(crate::UiPlatform(platform))
            .init_resource::<AccumulatedMouseScroll>()
            .add_plugins(ocw_render::camera::CameraPlugin);
        let window = app
            .world_mut()
            .spawn((PrimaryWindow, Window::default(), CursorOptions::default()))
            .id();
        assert!(update_until(&mut app, |c| c.rider_id().is_some()));
        frames(&mut app, 10);
        match before {
            "" => {}
            "wheel" => {
                app.insert_resource(AccumulatedMouseScroll {
                    unit: MouseScrollUnit::Line,
                    delta: Vec2::new(0.0, -1.0),
                });
                app.update();
                app.insert_resource(AccumulatedMouseScroll::default());
            }
            line => {
                run(&mut app, line);
            }
        }
        point(&mut app, window, Vec2::new(300.0, 300.0), Vec2::ZERO);
        tap(&mut app, KeyCode::KeyG);
        assert!(update_until(&mut app, |c| c.god().flying()));
        frames(&mut app, 60);
        (app, window)
    }

    /// The pointer moves to `at` as bevy_winit tells it, the mouse by `raw`.
    fn point(app: &mut App, window: Entity, at: Vec2, raw: Vec2) {
        app.world_mut()
            .get_mut::<Window>(window)
            .unwrap()
            .set_cursor_position(Some(at));
        app.world_mut().write_message(CursorMoved {
            window,
            position: at,
            delta: None,
        });
        app.insert_resource(AccumulatedMouseMotion { delta: raw });
        app.update();
        app.insert_resource(AccumulatedMouseMotion::default());
    }

    /// Where the camera looks as drawn: (degrees to the right of north,
    /// degrees up).
    fn camera_looks(app: &mut App) -> (f32, f32) {
        let mut q = app
            .world_mut()
            .query_filtered::<&Transform, With<ocw_render::camera::FollowCamera>>();
        let f = q.single(app.world()).expect("the camera").forward();
        (f.x.atan2(-f.z).to_degrees(), f.y.asin().to_degrees())
    }

    /// Never locked, confined or hidden.
    fn assert_free(app: &App, window: Entity) {
        let c = app.world().get::<CursorOptions>(window).unwrap();
        assert_eq!(c.grab_mode, CursorGrabMode::None);
        assert!(c.visible);
    }

    /// The user's report of 2026-12-26 ("in unicorn mode, the mouse does
    /// not allow to view freely. moving the mouse up/down does not change
    /// anything … the cursor seems to be caught"): moving the pointer over
    /// the window, no button held, turns the camera as drawn up, down,
    /// left and right – also with a chase camera zoomed or turned on the
    /// road before, whose orbit used to hold the flight camera's height –
    /// in every view and flight model, on the desktop and in the browser;
    /// the pointer stays free and visible, after a click too, and the
    /// first Esc opens the menu.
    #[test]
    fn the_free_pointer_turns_the_drawn_view_every_way() {
        use crate::Platform::{Browser, Desktop};
        for (platform, before, view, model) in [
            (Desktop, "", "flight", "plane"),
            (Desktop, "wheel", "flight", "plane"),
            (Desktop, "wheel", "first", "plane"),
            (Desktop, "wheel", "flight", "hover"),
            (Desktop, "camera.orbit 40 30 9", "flight", "plane"),
            (Browser, "wheel", "flight", "plane"),
        ] {
            let case = format!("{platform:?}, before: {before:?}, {view}, {model}");
            let (mut app, window) = flying_with_camera(platform, before);
            run(&mut app, &format!("god.view {view}"));
            run(&mut app, &format!("god.flight {model}"));
            frames(&mut app, 5);
            // The first look ends the console's orbit.
            point(&mut app, window, Vec2::new(300.0, 301.0), Vec2::ZERO);
            point(&mut app, window, Vec2::new(300.0, 300.0), Vec2::ZERO);
            assert_free(&app, window);
            for (name, way) in [
                ("up", Vec2::new(0.0, -8.0)),
                ("down", Vec2::new(0.0, 8.0)),
                ("left", Vec2::new(-8.0, 0.0)),
                ("right", Vec2::new(8.0, 0.0)),
            ] {
                let a = camera_looks(&mut app);
                for k in 1..=10 {
                    let at = Vec2::new(300.0, 300.0) + way * k as f32;
                    point(&mut app, window, at, way);
                }
                let b = camera_looks(&mut app);
                // 80 px × 0.005 rad.
                let full = (80.0 * input::LOOK_RAD_PER_PX).to_degrees() as f32;
                let want = Vec2::new(way.x, -way.y) / 8.0 * full;
                let got = Vec2::new((b.0 - a.0 + 540.0).rem_euclid(360.0) - 180.0, b.1 - a.1);
                assert!(
                    got.distance(want) < 1.5,
                    "{case}, {name}: {got}, not {want}"
                );
                assert_free(&app, window);
                // Back to where it began.
                for k in (0..10).rev() {
                    let at = Vec2::new(300.0, 300.0) + way * k as f32;
                    point(&mut app, window, at, -way);
                }
            }
            // A click catches nothing.
            let press = |app: &mut App, down| {
                let mut b = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
                if down {
                    b.press(MouseButton::Left);
                } else {
                    b.release(MouseButton::Left);
                }
                app.update();
            };
            press(&mut app, true);
            assert_free(&app, window);
            press(&mut app, false);
            frames(&mut app, 70);
            assert_free(&app, window);
            // The first Esc opens the menu; the pointer is the menu's.
            tap(&mut app, KeyCode::Escape);
            assert!(
                app.world().resource::<ocw_render::menu::MenuView>().open,
                "{case}: Esc"
            );
            let a = drawn(&app);
            for k in 1..=10 {
                point(
                    &mut app,
                    window,
                    Vec2::new(300.0, 300.0 - 9.0 * k as f32),
                    Vec2::ZERO,
                );
            }
            assert!(turned(a, drawn(&app)).1.abs() < 0.02, "{case}: the menu's");
            run(&mut app, "menu close");
            frames(&mut app, 2);
            assert!(turned(a, drawn(&app)).1.abs() < 0.02, "{case}: no jump");
        }
    }

    /// The pointer stopped by the screen's edge: on the desktop the mouse
    /// pushed on looks on, in a browser (no motion there) the view turns
    /// gently; out of the window it stops.
    #[test]
    fn at_the_edge_the_view_turns_on() {
        for platform in [crate::Platform::Desktop, crate::Platform::Browser] {
            let (mut app, window) = flying_with_camera(platform, "wheel");
            for y in [200.0, 100.0, 0.0] {
                point(
                    &mut app,
                    window,
                    Vec2::new(640.0, y),
                    Vec2::new(0.0, -100.0),
                );
            }
            let a = camera_looks(&mut app);
            for _ in 0..25 {
                if platform == crate::Platform::Desktop {
                    app.insert_resource(AccumulatedMouseMotion {
                        delta: Vec2::new(0.0, -4.0),
                    });
                }
                app.update();
            }
            let b = camera_looks(&mut app);
            assert!(b.1 > a.1 + 8.0, "{platform:?}: {a:?} → {b:?}");
            // Out of the window: ahead again after a moment.
            app.insert_resource(AccumulatedMouseMotion::default());
            app.world_mut()
                .get_mut::<Window>(window)
                .unwrap()
                .set_cursor_position(None);
            app.world_mut().write_message(CursorLeft { window });
            frames(&mut app, 200);
            assert!(camera_looks(&mut app).1 < a.1 - 40.0, "{platform:?}");
        }
    }

    /// Out of the window: as bevy_winit tells it.
    fn leave(app: &mut App, window: Entity) {
        app.world_mut()
            .get_mut::<Window>(window)
            .unwrap()
            .set_cursor_position(None);
        app.world_mut().write_message(CursorLeft { window });
        app.update();
    }

    /// In a window the pointer leaves at the top while the plane's view
    /// eases back ahead: every later push up must look up again, not only
    /// the first (found in the review of the free pointer) – with the rest
    /// outside or without, on the desktop and in the browser, also with
    /// invert Y; down likewise.
    #[test]
    fn in_a_window_every_look_up_reaches_up_again() {
        use crate::Platform::{Browser, Desktop};
        for (platform, invert, up) in [
            (Desktop, false, true),
            (Desktop, true, true),
            (Browser, false, true),
            (Desktop, false, false),
        ] {
            let (mut app, window) = flying_with_camera(platform, "");
            if invert {
                run(&mut app, "god.invert on");
            }
            let height = app.world().get::<Window>(window).unwrap().height();
            // From the top edge down, or mirrored.
            let place = |y: f32| Vec2::new(640.0, if up { y } else { height - y });
            let sky = if up == invert { -1.0 } else { 1.0 };
            point(&mut app, window, place(240.0), Vec2::ZERO);
            frames(&mut app, 200);
            let ahead = camera_looks(&mut app).1;
            for round in 1..=4 {
                let case = format!("{platform:?}, invert {invert}, up {up}, round {round}");
                for y in [200.0, 150.0, 100.0, 50.0, 2.0] {
                    point(&mut app, window, place(y), Vec2::ZERO);
                }
                let looked = (camera_looks(&mut app).1 - ahead) * sky;
                assert!(looked > 25.0, "{case}: {looked}");
                leave(&mut app, window);
                if round % 2 == 1 {
                    // It eases back ahead meanwhile.
                    frames(&mut app, 200);
                }
                for y in [2.0, 50.0, 100.0, 150.0, 200.0, 240.0] {
                    point(&mut app, window, place(y), Vec2::ZERO);
                }
                let back = (camera_looks(&mut app).1 - ahead) * sky;
                assert!(back.abs() < 8.0, "{case}: in again: {back}");
            }
        }
    }

    /// The hover model turns on for ever: right through the right edge,
    /// in again, right again.
    #[test]
    fn in_a_window_hover_turns_on_and_on() {
        let (mut app, window) = flying_with_camera(crate::Platform::Desktop, "");
        run(&mut app, "god.flight hover");
        point(&mut app, window, Vec2::new(1080.0, 300.0), Vec2::ZERO);
        let mut turned = 0.0;
        let mut was = camera_looks(&mut app).0;
        for _ in 0..4 {
            for x in [1130.0, 1180.0, 1230.0, 1278.0] {
                point(&mut app, window, Vec2::new(x, 300.0), Vec2::ZERO);
            }
            leave(&mut app, window);
            for x in [1278.0, 1230.0, 1180.0, 1130.0, 1080.0] {
                point(&mut app, window, Vec2::new(x, 300.0), Vec2::ZERO);
            }
            let is = camera_looks(&mut app).0;
            turned += (is - was + 540.0).rem_euclid(360.0) - 180.0;
            was = is;
        }
        assert!(turned > 180.0, "{turned}");
    }

    /// `camera.orbit` on the road is the ride's camera only: a later
    /// flight begins with its own.
    #[test]
    fn an_orbit_on_the_road_does_not_begin_the_flight() {
        let (mut plain, _) = flying_with_camera(crate::Platform::Desktop, "");
        let (mut app, _) = flying_with_camera(crate::Platform::Desktop, "camera.orbit 90 30 9");
        assert_eq!(*app.world().resource::<FlightOrbit>(), FlightOrbit(None));
        let (a, b) = (camera_looks(&mut plain), camera_looks(&mut app));
        assert!(
            (a.0 - b.0).abs() < 2.0 && (a.1 - b.1).abs() < 2.0,
            "{a:?} {b:?}"
        );
    }

    /// The console's `camera.orbit` still looks at the unicorn from its
    /// side (scenes, videos) and ends with the flight; the ride's own
    /// chase camera is as it was.
    #[test]
    fn the_consoles_orbit_shows_the_unicorn_from_its_side() {
        let (mut app, _) = flying_with_camera(crate::Platform::Desktop, "");
        let ahead = camera_looks(&mut app);
        run(&mut app, "camera.orbit 90 8 7");
        app.update();
        let side = camera_looks(&mut app);
        assert!((side.0 - ahead.0).abs() > 60.0, "{ahead:?} {side:?}");
        frames(&mut app, 100);
        assert!(app.world().resource::<FlightOrbit>().0.is_some());
        tap(&mut app, KeyCode::KeyG);
        assert!(update_until(&mut app, |c| c.god().phase() == Phase::Riding));
        frames(&mut app, 2);
        assert_eq!(*app.world().resource::<FlightOrbit>(), FlightOrbit(None));
        let o = *app.world().resource::<ocw_render::camera::CameraOrbit>();
        assert!((o.yaw - 90f32.to_radians()).abs() < 1e-3);
    }

    /// The console's mouse goes the way of the real one.
    #[test]
    fn god_pointer_turns_the_view_like_the_mouse() {
        let mut app = flying_app();
        let a = drawn(&app);
        run(&mut app, "god.pointer 100 -80 0.5");
        frames(&mut app, 40);
        let (yaw, pitch, _) = turned(a, drawn(&app));
        assert!((yaw + 50.0 * input::LOOK_RAD_PER_PX).abs() < 0.02, "{yaw}");
        assert!(
            (pitch - 40.0 * input::LOOK_RAD_PER_PX).abs() < 0.02,
            "{pitch}"
        );
    }

    /// The console's two fingers go the way of the real ones.
    #[test]
    fn god_scroll_turns_the_view_like_a_touchpad() {
        let mut app = flying_app();
        let a = drawn(&app);
        run(&mut app, "god.scroll 100 0 0.5");
        frames(&mut app, 40);
        let (yaw, _, scale) = turned(a, drawn(&app));
        assert!((yaw + 50.0 * input::LOOK_RAD_PER_PX).abs() < 0.02, "{yaw}");
        assert_eq!(scale, 1.0);
        assert_eq!(app.world().resource::<ScrollFeed>().0, None);
    }
}
