//! The line of a planned ride the rider subscribed to (spec 3.2.8 stage 9):
//! its room is open. In the start room, on any page, in the workshop and in
//! a ride; the model is [`ocw_client::menu::planned`], the drawing
//! [`ocw_render::ride_line`], this the glue of both apps.
//!
//! Nothing here ends a ride: its *Join* is a press like any other. In the
//! start room it joins, in a ride [`Page::JoinOpened`] asks first.
//!
//! **Pressed** with a function key that is bound to nothing (the first free
//! one of F9, F8, …), Select held + the pad's confirm button, the mouse or a
//! finger on its button. Such a press is the line's alone, and it does nothing
//! for [`QUIET_S`] after the line came or moved: until then it is meant for
//! what was there before.

use std::collections::HashMap;

use bevy::ecs::message::{MessageCursor, Messages};
use bevy::input::InputSystems;
use bevy::input::touch::{TouchInput, TouchPhase};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use clap::{Arg, Command};
use ocw_client::bindings::ACTIONS;
use ocw_client::menu::model::{Action, Page, RideMode};
use ocw_client::menu::planned::{Around, JOIN_RIDE_COMMAND, Line, SUBSCRIBE_COMMAND};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_render::ride_line::{RideLineBoxes, RideLineText, RideLineView};

use crate::bindings::ActiveBindings;
use crate::menu::MenuState;
use crate::planned::ServerRides;
use crate::rooms::RoomsSource;

/// How long the line takes no press after it came or moved (s).
pub const QUIET_S: f64 = 0.6;
/// The setting: whether there is a line at all.
const SETTING: &str = "display.ride_messages";
/// Where a line that ended a hosted ride waits for the start room (s).
const TO_ROOM_S: f64 = 20.0;
/// The keys of the line: the first two that no action has. (F10 opens the
/// window's menu on Windows, F1 and F12 are the help's and the console's.)
const KEYS: [(&str, KeyCode); 9] = [
    ("F9", KeyCode::F9),
    ("F8", KeyCode::F8),
    ("F7", KeyCode::F7),
    ("F6", KeyCode::F6),
    ("F5", KeyCode::F5),
    ("F4", KeyCode::F4),
    ("F3", KeyCode::F3),
    ("F2", KeyCode::F2),
    ("F11", KeyCode::F11),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Button {
    Join,
    Away,
}

/// What the rider used last: the line names its keys.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Hand {
    #[default]
    Keys,
    Pad,
    Finger,
}

/// The line on the screen.
#[derive(Resource, Debug, Default)]
pub struct RideLine {
    /// How often its soft tone was wanted (the apps' audio plays a new one).
    pub tones: u32,
    line: Option<Line>,
    /// Where it was drawn in the last frame, and until when it is quiet.
    drawn: Option<Rect>,
    quiet_s: f64,
    hand: Hand,
    /// The fingers that came down on it, and on which button.
    fingers: HashMap<u64, Option<Button>>,
    pressed: Option<Button>,
    /// The ride its *Join* was pressed for last.
    asked: Option<u32>,
    chord: bool,
    /// Until when the question it opened takes no press.
    question_s: Option<f64>,
    /// The ride to join once the hosted one has ended, and until when.
    then: Option<(u32, f64)>,
}

impl RideLine {
    /// A gamepad's Select was part of the line's own press in this frame (the
    /// microphone is Select alone).
    pub fn chord(&self) -> bool {
        self.chord
    }
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<RideLine>()
        .init_resource::<RideLineView>()
        .init_resource::<RideLineBoxes>()
        .add_systems(
            PreUpdate,
            (
                fingers
                    .before(InputSystems)
                    .before(bevy::input::touch::touch_screen_input_system),
                presses.after(InputSystems),
            ),
        )
        .add_systems(
            Update,
            follow
                .after(crate::planned::PlannedSet)
                .before(crate::menu::menu_input),
        )
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(SUBSCRIBE_COMMAND)
                .about(
                    "Subscribe to a planned ride, or not any more: a line says when its room opens",
                )
                .arg(ride_arg())
                .arg(Arg::new("to").required(true).value_parser(["on", "off"])),
            |world, m| {
                let key = m.get_one::<u32>("ride").copied().unwrap_or(0);
                let on = m.get_one::<String>("to").is_some_and(|v| v == "on");
                crate::planned::subscribe(world, key, on)
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("planned.line")
                .about("Press a button of the line of a planned ride whose room is open")
                .arg(
                    Arg::new("button")
                        .required(true)
                        .value_parser(["join", "away"]),
                ),
            |world, m| {
                let join = m.get_one::<String>("button").is_some_and(|b| b == "join");
                let mut l = world.resource_mut::<RideLine>();
                if l.line.is_none() {
                    return Err("no planned ride has a line now".into());
                }
                l.pressed = Some(if join { Button::Join } else { Button::Away });
                Ok(String::new())
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(JOIN_RIDE_COMMAND)
                .about("Join the open room of a planned ride (a ride now ends first)")
                .arg(ride_arg()),
            |world, m| join(world, m.get_one::<u32>("ride").copied().unwrap_or(0)),
        ));
}

fn ride_arg() -> Arg {
    Arg::new("ride")
        .required(true)
        .value_parser(clap::value_parser!(u32))
}

/// Its two keys for these bindings.
fn free_keys(b: Option<&ActiveBindings>) -> [Option<(&'static str, KeyCode)>; 2] {
    let default = ActiveBindings::default();
    let b = b.unwrap_or(&default);
    let taken = |name: &str| {
        ACTIONS.iter().any(|a| {
            b.keys_of(a.action)
                .any(|k| k.strip_prefix("Shift+").unwrap_or(k) == name)
        })
    };
    let mut free = KEYS.into_iter().filter(|(n, _)| !taken(n));
    [free.next(), free.next()]
}

/// Whether the pad's buttons are swapped (`controls.pad_confirm`).
fn swapped(world: &World) -> bool {
    world
        .get_resource::<crate::settings::UserSettings>()
        .is_some_and(|s| s.value("controls.pad_confirm").to_string() == "east")
}

fn at(boxes: &RideLineBoxes, p: Vec2) -> Option<Button> {
    let on = |r: Option<Rect>| r.is_some_and(|r| r.contains(p));
    match (on(boxes.join), on(boxes.away)) {
        (true, _) => Some(Button::Join),
        (_, true) => Some(Button::Away),
        _ => None,
    }
}

/// A finger that comes down on the line is the line's until it is lifted:
/// nothing else sees it.
fn fingers(
    touches: Option<ResMut<Messages<TouchInput>>>,
    mut seen: Local<MessageCursor<TouchInput>>,
    boxes: Res<RideLineBoxes>,
    time: Res<Time>,
    mut line: ResMut<RideLine>,
) {
    let Some(mut touches) = touches else { return };
    if seen.is_empty(&touches) {
        return;
    }
    let line = line.bypass_change_detection();
    line.hand = Hand::Finger;
    if boxes.body.is_none() && line.fingers.is_empty() {
        seen.clear(&touches);
        return;
    }
    let quiet = time.elapsed_secs_f64() < line.quiet_s;
    for t in seen.read_mut(&mut touches) {
        match t.phase {
            TouchPhase::Started if boxes.body.is_some_and(|b| b.contains(t.position)) => {
                let on = at(&boxes, t.position).filter(|_| !quiet);
                line.fingers.insert(t.id, on);
            }
            TouchPhase::Started | TouchPhase::Moved => {
                if !line.fingers.contains_key(&t.id) {
                    continue;
                }
            }
            TouchPhase::Ended | TouchPhase::Canceled => {
                let Some(on) = line.fingers.remove(&t.id) else {
                    continue;
                };
                if t.phase == TouchPhase::Ended && on.is_some() && at(&boxes, t.position) == on {
                    line.pressed = on;
                }
            }
        }
        t.phase = TouchPhase::Canceled;
    }
}

/// The line's keys, pad buttons and the mouse: taken before anything else
/// reads this frame's input.
fn presses(world: &mut World) {
    let now = crate::now(world);
    let mut q = world.query::<&Gamepad>();
    let pad = q.iter(world).any(|p| p.get_just_pressed().next().is_some());
    let key = world
        .get_resource::<ButtonInput<KeyCode>>()
        .is_some_and(|k| k.get_just_pressed().next().is_some());
    let mouse = world
        .get_resource::<ButtonInput<MouseButton>>()
        .is_some_and(|b| b.just_pressed(MouseButton::Left));
    let boxes = *world.resource::<RideLineBoxes>();
    let mut line = world.resource_mut::<RideLine>();
    let l = line.bypass_change_detection();
    l.chord = false;
    if pad {
        l.hand = Hand::Pad;
    } else if key || mouse {
        l.hand = Hand::Keys;
    }
    let (Some(body), true) = (boxes.body, pad || key || mouse) else {
        return;
    };
    let (quiet, joins) = (now < l.quiet_s, l.line.as_ref().is_some_and(|l| l.join));
    if mouse {
        let mut windows = world.query_filtered::<&Window, With<PrimaryWindow>>();
        let cursor = windows.iter(world).next().and_then(Window::cursor_position);
        if let Some(c) = cursor.filter(|c| body.contains(*c)) {
            world
                .resource_mut::<ButtonInput<MouseButton>>()
                .reset(MouseButton::Left);
            if !quiet {
                world.resource_mut::<RideLine>().pressed = at(&boxes, c);
            }
        }
    }
    if world
        .get_resource::<ConsoleState>()
        .is_some_and(ConsoleState::is_open)
        || crate::text_entry::typing(world)
        || world
            .get_resource::<crate::bindings::BindCapture>()
            .is_some_and(|c| c.0.is_some())
    {
        return;
    }
    let buttons = [Button::Join, Button::Away];
    // (At its end it has no *Join*: that press is still for the line, and does
    // nothing.)
    let there = |b: &Button| *b == Button::Away || joins;
    let mut pressed = None;
    let mut taken = false;
    if key {
        let codes = free_keys(world.get_resource::<ActiveBindings>());
        let mut keys = world.resource_mut::<ButtonInput<KeyCode>>();
        for (b, code) in buttons.into_iter().zip(codes) {
            if let Some((_, code)) = code
                && keys.clear_just_pressed(code)
            {
                pressed = Some(b).filter(there);
            }
        }
    }
    if pad {
        let mut on = [GamepadButton::South, GamepadButton::East];
        if swapped(world) {
            on.reverse();
        }
        let mut pads = world.query::<&mut Gamepad>();
        for mut p in pads.iter_mut(world) {
            if !p.pressed(GamepadButton::Select) {
                continue;
            }
            for (b, on) in buttons.into_iter().zip(on) {
                if p.just_pressed(on) {
                    p.digital_mut().reset(on);
                    taken = true;
                    pressed = Some(b).filter(there);
                }
            }
        }
        world.resource_mut::<RideLine>().chord = taken;
    }
    if pressed.is_some() && !quiet {
        world.resource_mut::<RideLine>().pressed = pressed;
    }
}

/// Whether something else has the screen or the rider's word now: a ride
/// that is loaded or joined, and the questions on the way there.
fn waits(world: &World) -> bool {
    let menu = world
        .get_resource::<MenuState>()
        .and_then(|m| m.menu.page());
    let loading = crate::room::in_room(world)
        && world
            .get_resource::<crate::room::RoomPages>()
            .is_some_and(|p| p.loading.is_some());
    let covered = world
        .get_resource::<crate::start_cover::StartCover>()
        .is_some_and(crate::start_cover::StartCover::covered);
    let line = world.resource::<RideLine>();
    loading
        || covered
        || line.then.is_some()
        || crate::rooms::joining(world)
        || matches!(
            menu,
            Some(
                Page::JoinOpened
                    | Page::NoTrainer
                    | Page::WaitTrainer
                    | Page::LoadingRide
                    | Page::NotStarted
                    | Page::ConfirmTrust
                    | Page::ConfirmEndHosted
            )
        )
}

/// Each frame: the line now, its tone, and what was pressed on it.
fn follow(world: &mut World) {
    if world.resource::<RideLine>().then.is_some() {
        go_on(world);
    }
    let on = world
        .get_resource::<crate::settings::UserSettings>()
        .is_none_or(|s| s.on(SETTING));
    let mut rides = world.resource_mut::<ServerRides>();
    if rides.0.tells != on {
        rides.0.tells = on;
    }
    if !rides.0.has_subscriptions() && world.resource::<RideLine>().line.is_none() {
        world
            .resource_mut::<RideLine>()
            .bypass_change_detection()
            .pressed = None;
        return;
    }
    let now = crate::now(world);
    let drawn = world.resource::<RideLineBoxes>().body;
    let line = if waits(world) {
        None
    } else {
        let card = crate::planned::open_card(world);
        let riding = world
            .get_resource::<RoomsSource>()
            .cloned()
            .filter(|_| !crate::room::in_room(world))
            .and_then(|s| (s.riding)(world, &(s.url)(world)?));
        let server = crate::planned::server_ms(world);
        let around = Around {
            card,
            riding: riding.as_deref(),
            on,
            // (The box is of the last frame's line.)
            drawn: drawn.is_some() && world.resource::<RideLine>().line.is_some(),
        };
        // (Every frame: nothing on the wall follows from it.)
        let mut p = world.resource_mut::<ServerRides>();
        p.bypass_change_detection()
            .0
            .follow_line(around, server, now)
    };
    let mut l = world.resource_mut::<RideLine>();
    let l = l.bypass_change_detection();
    let same = |a: &Option<Line>, b: &Option<Line>| match (a, b) {
        (Some(a), Some(b)) => (a.key, a.join) == (b.key, b.join),
        (None, None) => true,
        _ => false,
    };
    let still = match (l.drawn, drawn) {
        (Some(a), Some(b)) => {
            (a.min - b.min).abs().max_element() < 4.0 && (a.max - b.max).abs().max_element() < 4.0
        }
        (None, None) => true,
        _ => false,
    };
    let as_it_was = same(&l.line, &line);
    if !as_it_was || !still {
        l.quiet_s = now + QUIET_S;
    }
    if !as_it_was || !still {
        // (A press for the line before, or for where it was.)
        l.pressed = None;
        l.fingers.values_mut().for_each(|on| *on = None);
    }
    if let Some(n) = line.as_ref().filter(|_| !as_it_was) {
        info!("planned ride: {} - {}", n.title, n.says);
    }
    l.drawn = drawn;
    let pressed = l.pressed.take();
    let rings = line
        .as_ref()
        .filter(|n| n.rings && drawn.is_some() && as_it_was);
    let rang = rings.map(|n| n.key);
    l.tones = l.tones.wrapping_add(u32::from(rang.is_some()));
    l.line.clone_from(&line);
    let hand = l.hand;
    if let Some(key) = rang {
        let mut p = world.resource_mut::<ServerRides>();
        p.bypass_change_detection().0.rang(key);
    }
    if let (Some(b), Some(n)) = (pressed, &line) {
        press(world, b, n);
    }
    show(world, line, hand);
}

fn press(world: &mut World, b: Button, line: &Line) {
    match b {
        Button::Join if line.join => {
            info!("planned ride: its line's Join was pressed");
            world.resource_mut::<RideLine>().asked = Some(line.key);
            if let Some(mut m) = world.get_resource_mut::<MenuState>() {
                m.queue(Action::JoinPlanned(line.key));
            }
        }
        Button::Join => {}
        Button::Away => {
            world.resource_mut::<ServerRides>().0.put_away(line.key);
        }
    }
}

fn show(world: &mut World, line: Option<Line>, hand: Hand) {
    let text = line.map(|n| {
        let keys = match hand {
            Hand::Keys => free_keys(world.get_resource::<ActiveBindings>())
                .map(|k| k.map(|k| k.0.to_owned()).unwrap_or_default()),
            Hand::Pad if swapped(world) => ["Select + B".into(), "Select + A".into()],
            Hand::Pad => ["Select + A".into(), "Select + B".into()],
            Hand::Finger => Default::default(),
        };
        RideLineText {
            title: n.title,
            says: n.says,
            join: n.join.then(|| "Join".into()),
            away: if n.join { "Not now" } else { "OK" }.into(),
            keys,
            finger: hand == Hand::Finger,
        }
    });
    world
        .resource_mut::<RideLineView>()
        .set_if_neq(RideLineView(text));
}

/// Before the menu's input: the question has come, and is quiet for a moment.
/// The second half of a double press on *Join* does not end the ride.
pub(crate) fn prepare(world: &mut World) {
    let asks = world
        .get_resource::<MenuState>()
        .is_some_and(|m| m.menu.page() == Some(Page::JoinOpened));
    let now = crate::now(world);
    if let Some(mut l) = world.get_resource_mut::<RideLine>() {
        let l = l.bypass_change_detection();
        l.question_s = asks.then(|| l.question_s.unwrap_or(now + QUIET_S));
    }
}

pub(crate) fn question_just_came(world: &World) -> bool {
    world
        .get_resource::<RideLine>()
        .and_then(|l| l.question_s)
        .is_some_and(|t| crate::now(world) < t)
}

/// What [`Page::JoinOpened`] says: the ride that opens, and what becomes of
/// this one.
pub(crate) fn question(world: &World) -> Vec<String> {
    // (The menu itself is not in the world while it draws its page.)
    let key = world.get_resource::<RideLine>().and_then(|l| l.asked);
    let ride = world
        .get_resource::<ServerRides>()
        .zip(key)
        .and_then(|(p, k)| p.0.join_text(k))
        .unwrap_or_default();
    let mode = world
        .get_resource::<crate::menu::MenuRideMode>()
        .map_or(RideMode::Alone, |m| m.0);
    let keeping = world
        .get_resource::<crate::room::RoomPages>()
        .map(|p| p.keeping.clone())
        .unwrap_or_default();
    ocw_client::menu::room::join_opened_text(ride, mode, &keeping)
}

/// [`JOIN_RIDE_COMMAND`]. A hosted ride ends in the start room first, and the
/// app joins from there.
fn join(world: &mut World, key: u32) -> Result<String, String> {
    let room = world
        .resource::<ServerRides>()
        .0
        .room_of(key)
        .ok_or("no such ride")?;
    let hosting = world
        .get_resource::<crate::menu::MenuRideMode>()
        .is_some_and(|m| matches!(m.0, RideMode::Hosting { .. }));
    if hosting && !crate::room::in_room(world) {
        if !crate::room::ends_in_room(world) {
            let why = "You host a shared ride: stop hosting before joining another.";
            crate::rooms::not_started(world, why.into());
            return Err(why.into());
        }
        let until = crate::now(world) + TO_ROOM_S;
        world.resource_mut::<RideLine>().then = Some((key, until));
        world
            .resource_mut::<ConsoleState>()
            .queue(ocw_client::menu::room::TO_ROOM.to_owned());
        return Ok("ending the hosted ride first".into());
    }
    crate::rooms::join(world, &room, None)
        .inspect_err(|e| crate::rooms::not_started(world, e.clone()))
}

/// The hosted ride has ended: now the ride that was asked for. (It goes on
/// where it could not be saved: the rider was told.)
fn go_on(world: &mut World) {
    let now = crate::now(world);
    let Some((key, until)) = world.resource::<RideLine>().then else {
        return;
    };
    let there = crate::room::in_room(world);
    if there || now > until {
        world.resource_mut::<RideLine>().then = None;
    }
    if there {
        let _ = join(world, key);
    }
}
