//! What the power keys (↑ / ↓) share between the apps beside the pure
//! [`ocw_client::input::KeyThrottle`] (spec 3.2 *Power source and the power
//! keys*): the pair of keys that sets the rider's watts while flying as a
//! unicorn ([`flight_throttle_keys`]), the gamepad axes that rest at their
//! end ([`park_resting_axes`]), and the app log's line for every press
//! ([`log_power_keys`]): what the trainer gives, what the keys add, and why
//! a press did nothing – so a log says which it was when "the up key does
//! not work".

use std::collections::HashMap;

use bevy::input::ButtonState;
use bevy::input::gamepad::RawGamepadEvent;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use ocw_client::bindings::{Action, ORBIT_KEYS};
use ocw_client::client::ClientCore;
use ocw_client::input::ThrottleKeys;
use ocw_render::menu::InputContext;

use crate::bindings::{ActiveBindings, key_code, key_name_of};

/// The rider's power keys in unicorn flight (O / K, spec 3.2 *The rider's
/// watts in flight*), as the throttle's up and down.
pub fn flight_throttle_keys<'a>(
    b: &ActiveBindings,
    keys: &ButtonInput<KeyCode>,
    pads: impl IntoIterator<Item = &'a Gamepad> + Clone,
) -> ThrottleKeys {
    let (up, down) = (Action::RiderPowerUp, Action::RiderPowerDown);
    ThrottleKeys {
        up_pressed: b.just_pressed(up, keys, pads.clone()),
        up_held: b.pressed(up, keys, pads.clone()),
        down_pressed: b.just_pressed(down, keys, pads.clone()),
        down_held: b.pressed(down, keys, pads),
        ..default()
    }
}

/// The flight HUD's rider part: "rider 220 W (+100 keys)"; the virtual
/// trainer's and the keys' power are one number, as in the ride's line.
pub fn rider_power_text(c: &ClientCore) -> String {
    let keys = c.key_power_on_trainer_w();
    let part = if keys == 0.0 {
        String::new()
    } else {
        format!(" ({keys:+.0} keys)")
    };
    format!("rider {:.0} W{part}", c.power_w())
}

// ------------------------------------------- axes that rest at their end

/// A stick axis whose first reading is at least this far out rests there.
const PARKED_FROM: f32 = 0.9;
/// … until it has been seen nearer to the centre than this.
const PARKED_UNTIL: f32 = 0.5;

/// Whether each stick axis has been seen in use (`true`) or still rests at
/// its end since its first reading (`false`).
#[derive(Debug, Default)]
pub struct AxisRest(HashMap<(Entity, GamepadAxis), bool>);

impl AxisRest {
    /// A new reading `v` of an axis: whether it counts.
    fn reads(&mut self, axis: (Entity, GamepadAxis), v: f32) -> bool {
        let used = self.0.entry(axis).or_insert(v.abs() < PARKED_FROM);
        *used |= v.abs() < PARKED_UNTIL;
        *used
    }
}

/// Keeps a stick axis at 0 whose **first** reading is at its end until it
/// has come away from it. A wireless keyboard's or mouse's receiver may
/// offer a gamepad that has none: all its axes read −32767. Its first event
/// then held "stop" for good, which takes back every ↑ in the ride, and in
/// unicorn flight held the speed and the view's pitch against the keys and
/// the mouse. (`RidePads`' own guard did not see it: a `Gamepad` reads 0 on
/// every axis before its first event, so the stick looked centred.) A hand
/// on a real stick passes the values in between and counts at once.
pub fn park_resting_axes(
    // The raw events: Bevy writes a changed one only when the value differs
    // from the `Gamepad`'s, which this holds at 0.
    mut events: MessageReader<RawGamepadEvent>,
    mut pads: Query<(Entity, &mut Gamepad)>,
    mut rest: Local<AxisRest>,
) {
    rest.0.retain(|(e, _), _| pads.contains(*e));
    let mut parked = Vec::new();
    for ev in events.read() {
        let RawGamepadEvent::Axis(ev) = ev else {
            continue;
        };
        let axis = (ev.gamepad, ev.axis);
        parked.retain(|a| *a != axis);
        if !rest.reads(axis, ev.value) {
            parked.push(axis);
        }
    }
    for (e, axis) in parked {
        if let Ok((_, mut pad)) = pads.get_mut(e) {
            pad.analog_mut().set(axis, 0.0);
        }
    }
}

// ---------------------------------------------------------- the log line

/// The four actions that set watts.
const POWER_ACTIONS: [Action; 4] = [
    Action::Faster,
    Action::Stop,
    Action::RiderPowerUp,
    Action::RiderPowerDown,
];

/// The power action `code` is bound to, if any (Shift left out).
fn action_of(b: &ActiveBindings, code: KeyCode) -> Option<Action> {
    POWER_ACTIONS
        .into_iter()
        .find(|a| b.keys_of(*a).any(|k| key_code(k) == Some(code)))
}

/// Why a press of `a` does not change the rider's watts now, or `None`.
fn ignored(world: &World, a: Option<Action>, code: Option<KeyCode>) -> Option<String> {
    let Some(a) = a else {
        return Some("this key is bound to nothing (only the arrow keys themselves are)".into());
    };
    if crate::room::in_room(world) {
        return Some("the start room is open".into());
    }
    let Some(c) = crate::client(world) else {
        return Some("no ride".into());
    };
    match world.get_resource::<InputContext>() {
        None | Some(InputContext::Ride) => {}
        Some(InputContext::Menu) => return Some("the menu has the keys".into()),
        Some(InputContext::Console) => return Some("the console has the keys".into()),
        Some(InputContext::Workshop) => return Some("the workshop has the keys".into()),
        Some(InputContext::Sharing) => return Some("the trainer is shared with a browser".into()),
    }
    let in_flight = a.def().in_flight;
    if c.god().active() && !in_flight {
        return Some(format!(
            "in unicorn flight it is the unicorn's speed ({:.0} km/h)",
            c.god().flight().speed() * 3.6
        ));
    }
    if !c.god().active() && in_flight {
        return Some("this key counts in unicorn flight only".into());
    }
    let shift = world
        .get_resource::<ButtonInput<KeyCode>>()
        .is_some_and(|k| k.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]));
    if shift
        && code
            .and_then(key_name_of)
            .is_some_and(|n| ORBIT_KEYS.contains(&n))
    {
        return Some("Shift is held: the arrows turn the camera".into());
    }
    c.power_held_note().map(str::to_owned)
}

/// The gamepads, with their names.
type PadsState = QueryState<(Entity, &'static Gamepad, Option<&'static Name>)>;

/// The state behind a press: "trainer 100 W + keys 25 W = 125 W at
/// 3.2 km/h", and a gamepad that pushes against the keys.
fn state_text(world: &World, pads: &mut PadsState) -> String {
    let mut s = match crate::client(world) {
        Some(c) => format!(
            "{}: {:.0} W + keys {:.0} W = {:.0} W at {:.1} km/h{}",
            c.power_source().label(),
            c.device_power_w(),
            c.key_power_w(),
            c.power_w(),
            c.state().speed * 3.6,
            if c.braking() { ", braking" } else { "" }
        ),
        None => "no ride".into(),
    };
    for (_, p, name) in pads.iter(world) {
        let y = p.get(GamepadAxis::LeftStickY).unwrap_or(0.0);
        let lt = p.get(GamepadButton::LeftTrigger2).unwrap_or(0.0);
        let rt = p.get(GamepadButton::RightTrigger2).unwrap_or(0.0);
        if y.abs() > 0.2 || lt > 0.2 || rt > 0.2 {
            let name = name.map_or("gamepad", |n| n.as_str());
            s.push_str(&format!(
                "; {name}: stick y {y:.2}, triggers {lt:.2} / {rt:.2}"
            ));
        }
    }
    s
}

/// One line in the app's log (the browser's page log) for every press and
/// release of a power key and every push of a gamepad's throttle: the
/// source, the trainer's part, the keys' part, the total, and why a press
/// did nothing. After the apps' own systems, so it says what came of it. A
/// key that types an arrow without being the arrow key (a keypad's 8 with
/// Num Lock off) is named too.
pub fn log_power_keys(
    world: &mut World,
    pads: &mut PadsState,
    mut cursor: Local<bevy::ecs::message::MessageCursor<KeyboardInput>>,
    mut throttle: Local<crate::controls::RidePads>,
) {
    let typed = world
        .get_resource::<Messages<KeyboardInput>>()
        .is_some_and(|m| cursor.len(m) > 0);
    if !typed && pads.iter(world).next().is_none() {
        return;
    }
    let mut presses: Vec<(String, Option<Action>, Option<KeyCode>, bool)> = Vec::new();
    let b = world
        .get_resource::<ActiveBindings>()
        .cloned()
        .unwrap_or_default();
    if let Some(events) = world.get_resource::<Messages<KeyboardInput>>() {
        for e in cursor.read(events) {
            let action = action_of(&b, e.key_code);
            let arrow = matches!(e.logical_key, Key::ArrowUp | Key::ArrowDown);
            if !e.repeat && (action.is_some() || arrow) {
                presses.push((
                    format!("key {:?}", e.key_code),
                    action,
                    Some(e.key_code),
                    e.state == ButtonState::Pressed,
                ));
            }
        }
    }
    let pad = throttle.read_bound(pads.iter(world).map(|(e, p, _)| (e, p)), &b);
    for (pressed, what, a) in [
        (pad.up_pressed, "gamepad faster", Action::Faster),
        (pad.down_pressed, "gamepad stop", Action::Stop),
    ] {
        if pressed {
            presses.push((what.into(), Some(a), None, true));
        }
    }
    for (what, action, code, down) in presses {
        // A key released: what the hold came to. One bound to nothing did
        // nothing to say.
        if !down && action.is_none() {
            continue;
        }
        let state = state_text(world, pads);
        let how = if down { "pressed" } else { "released" };
        let why = down
            .then(|| ignored(world, action, code))
            .flatten()
            .map(|w| format!(" (no change: {w})"))
            .unwrap_or_default();
        let line = format!("power keys: {what} {how}: {state}{why}");
        info!("{line}");
        world.get_resource_or_init::<LastPowerKey>().0 = line;
    }
}

/// The last line [`log_power_keys`] wrote (both apps' tests read it).
#[derive(Resource, Debug, Default, Clone, PartialEq, Eq)]
pub struct LastPowerKey(pub String);
