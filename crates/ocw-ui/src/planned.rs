//! The start room's *Planned rides* in both apps (spec 3.2.8 stage 7): the
//! questions to the server and what the pages, the row and the calendar on
//! the wall show of [`ocw_client::menu::planned`].
//!
//! Asked for like the open rooms ([`crate::rooms`]): every 30 s with one of
//! the pages open, every 60 s with only the wall in sight, less often while
//! the server does not answer, never in a ride, and nobody with
//! `net.public_server` off. The ride whose card is seen is asked for once a
//! minute more: when its room opens.
//!
//! **Subscribed rides (stage 9)** have a slower question of their own, one at
//! a time and also in a ride: from an hour before the room opens
//! ([`Planned::subscribed_ask`]). They are kept on this device for each
//! server; what follows from the answers is [`crate::ride_line`]'s.
//!
//! **Waiting (stage 8):** the open card of a ride whose room opens within the
//! hour asks as the browser's page does ([`ocw_client::room_wait`]), counts
//! down by the server's clock and presses its own *Join* ([`joins_itself`]):
//! the way of a rider's press, with the question about a missing trainer.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::menu::model::{Action, Menu, Page};
use ocw_client::menu::open_rooms::{PAGE_EVERY_S, RowLook, WALL_EVERY_S, ask_after};
use ocw_client::menu::pages::{self as sub, Activate, Row};
use ocw_client::menu::planned::{
    self as model, ASK_COMMAND, FILE_COMMAND, Known, Planned, WAIT_COMMAND, subscribe_line,
};
use ocw_client::menu::planned_file::readable_file;
use ocw_client::menu::planned_time::LocalZone;
use ocw_client::menu::room::RoomRow;
use ocw_client::public::JoinInfo;
use ocw_client::room_wait::{Reply, ServerClock, poll_url};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_render::menu::{CompanionRow, ListRow, MenuCompanion, MenuSpot, MenuView};
use ocw_render::wall_calendar::{Sheet, arrow_rects, day_rect, on_face};
use ocw_render::workshop::WorkshopView;

use crate::menu::MenuState;
use crate::open_rooms::{ServerRooms, Wall};
use crate::rooms::{FetchTextFn, RoomsSource, TextInbox};
use crate::workshop::WorkshopState;
use crate::workshop::camera::{Pose, View};

/// Opening the page asks again when the last ask is older than this (s).
const REOPEN_S: f64 = 5.0;
/// An answer that takes longer does not come (s), and a calendar file's: the
/// app makes its own then.
const NO_ANSWER_S: f64 = 20.0;
const FILE_S: f64 = 6.0;
/// When a ride's room opens is asked for a ride that had the focus this long
/// (s), and an answer that takes longer than this does not come.
const REST_S: f64 = 0.6;
const NO_ROOM_ANSWER_S: f64 = 8.0;
/// Between two frames the computer's clock went this much (ms) further or
/// less than the app: it slept, or its clock was put right. A frame this
/// long (s) is a sleep the app's own clock counts.
const CLOCK_JUMP_MS: i64 = 2_000;
const ASLEEP_S: f64 = 5.0;
/// A finger or mouse button that is down when the card would join is waited
/// for this long (s): its press may be on *Do not join*.
const PRESS_WAIT_S: f64 = 1.0;
/// How long a first row that came by itself takes no press (s), as a room's
/// *Join*.
const JOIN_QUIET_S: f64 = 0.6;
/// A window at least this wide has room for the calendar beside the page:
/// its days can be pressed.
const SPOTS_MIN_ASPECT: f32 = 1.25;

/// Saves a file (name, text) and gives its path as the rider sees it.
pub type SaveFn = fn(&mut World, &str, &str) -> Result<String, String>;

/// The app's side of the planned rides.
#[derive(Resource, Clone)]
pub struct PlannedSource {
    pub fetch: Arc<FetchTextFn>,
    /// Saves a calendar file.
    pub save: Option<SaveFn>,
    /// The last list, kept for a start without the network.
    pub kept: fn(&World) -> Option<String>,
    pub keep: fn(&World, String),
    /// The subscribed rides of all servers, kept on this device; `None`: this
    /// app keeps none, and offers none.
    pub subscribed: Option<SubscribedStore>,
    /// The time (Unix ms) and the time zone; `None`: the computer's.
    pub now: Option<fn(&World) -> i64>,
    pub zone: Option<LocalZone>,
}

/// Where the subscribed rides are kept: a JSON object, each server's by its
/// join info's address.
#[derive(Debug, Clone, Copy)]
pub struct SubscribedStore {
    pub load: fn(&World) -> Option<String>,
    pub save: fn(&World, String),
}

/// What [`ServerRides`] is answered and followed in.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlannedSet;

/// The server's planned rides, as the app knows them.
#[derive(Resource, Debug, Clone, Default)]
pub struct ServerRides(pub Planned);

/// A calendar file on its way: the ride and its start, the file's name, the
/// app's own text.
struct Filing {
    key: u32,
    starts: i64,
    name: String,
    own: String,
    inbox: TextInbox,
    since_s: f64,
}

/// The question for a ride's room on its way: since when (s), and whether
/// this app was counted by it among those who wait.
struct Asked {
    key: u32,
    inbox: TextInbox,
    since_s: f64,
    counted: bool,
}

/// The fetches under way and what the rider looks at.
#[derive(Resource, Default)]
struct Rides {
    inbox: Option<TextInbox>,
    asked_s: Option<f64>,
    /// Tries without a list since the last one.
    failed: u32,
    /// The join info of the server asked (the outer `None`: not looked yet).
    url: Option<Option<String>>,
    /// The ride whose room was asked for, and when each is asked for next.
    room: Option<Asked>,
    next_ask: HashMap<u32, f64>,
    /// When the room of each subscribed ride is asked for next (s).
    sub_ask: HashMap<u32, f64>,
    /// The subscriptions as last kept, and the numbers of all this app had
    /// since its start: others in the file are another app's.
    kept_subs: serde_json::Value,
    had_subs: HashSet<String>,
    /// The server's clock beside the computer's, by its last answers.
    clock: ServerClock,
    clock_said: bool,
    /// This app among those who wait: any text, new for each run.
    token: String,
    /// The ride with the focus, since when.
    rest: Option<(u32, f64)>,
    file: Option<Filing>,
    /// The open card, its first row, and until when a new one is quiet.
    card: Option<(u32, String)>,
    quiet_s: Option<f64>,
    /// The open card joins at the next look at the input, and since when.
    joins_s: Option<f64>,
    /// Until when the question about the trainer, come by itself, is quiet.
    question_s: Option<f64>,
    /// The month beside the page: the day it follows, and how many months the
    /// rider turned it from there.
    day: Option<i64>,
    turned: i32,
}

/// Whether `page` is one of the planned rides'.
pub(crate) fn is_page(page: Option<Page>) -> bool {
    matches!(page, Some(Page::Sub(p)) if model::is_page(p))
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<Rides>()
        .init_resource::<ServerRides>()
        .add_systems(
            Update,
            (
                follow_url,
                follow_clock,
                tick,
                ask,
                pump,
                ask_room,
                ask_subscribed,
                pump_room,
                follow_card,
                keep_subscribed,
                pump_file,
                look,
                follow_wall,
            )
                .chain()
                .in_set(PlannedSet)
                .after(crate::open_rooms::follow_wall),
        )
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(ASK_COMMAND).about("Ask the public server for its planned rides now"),
            |world, _| {
                if join_info(world).is_none() {
                    return Err("this app uses no server".into());
                }
                world.resource_mut::<ServerRides>().0.try_again();
                refresh(world);
                // Its rooms too: one of the rides may be open.
                crate::rooms::ask_now(world);
                Ok("asking the server …".into())
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(FILE_COMMAND)
                .about("Save the calendar file of a planned ride")
                .arg(
                    Arg::new("ride")
                        .required(true)
                        .value_parser(clap::value_parser!(u32)),
                ),
            |world, m| file(world, m.get_one::<u32>("ride").copied().unwrap_or(0)),
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(WAIT_COMMAND)
                .about(
                    "Whether the open card of a planned ride joins by itself when its room opens",
                )
                .arg(
                    Arg::new("by_itself")
                        .required(true)
                        .value_parser(["on", "off"]),
                ),
            |world, m| {
                let on = m.get_one::<String>("by_itself").is_some_and(|v| v == "on");
                world.resource_mut::<ServerRides>().0.join_by_itself(on)?;
                Ok(if on {
                    "joins by itself when the room opens".into()
                } else {
                    "does not join by itself".into()
                })
            },
        ));
}

fn menu_page(world: &World) -> Option<Page> {
    world
        .get_resource::<MenuState>()
        .and_then(|m| m.menu.page())
}

fn join_info(world: &World) -> Option<String> {
    world.resource::<Rides>().url.clone().flatten()
}

/// The server changed (`net.public_server`): nothing of the other one is
/// left. The list kept from an earlier run is shown until this one answers.
fn follow_url(world: &mut World) {
    let (Some(rooms), Some(source)) = (
        world.get_resource::<RoomsSource>().cloned(),
        world.get_resource::<PlannedSource>().cloned(),
    ) else {
        return;
    };
    let url = (rooms.url)(world);
    if world.resource::<Rides>().url.as_ref() == Some(&url) {
        return;
    }
    let kept = url.as_ref().and_then(|u| {
        let v: serde_json::Value = serde_json::from_str(&(source.kept)(world)?).ok()?;
        let at = v.get("at")?.as_i64()?;
        (v.get("server")?.as_str()? == u).then_some(())?;
        Some((model::parse(v.get("list")?.as_str()?).ok()?, at))
    });
    *world.resource_mut::<Rides>() = Rides {
        url: Some(url.clone()),
        token: format!("{:016x}", random_bits()),
        ..default()
    };
    set_time(world);
    let mut p = world.resource_mut::<ServerRides>();
    p.0.can_file = source.save.is_some();
    p.0.reset(url.is_some());
    p.0.can_subscribe = source.subscribed.is_some();
    if let Some((rides, at)) = kept {
        p.0.kept(rides, at);
    }
    let all = all_subscribed(world);
    if let Some(mine) = url.and_then(|u| all.get(&u).cloned()) {
        world
            .resource_mut::<ServerRides>()
            .0
            .set_subscriptions(&mine);
    }
    // (As it reads back: only what changes is written.)
    let now = world.resource::<ServerRides>().0.subscriptions();
    let mut r = world.resource_mut::<Rides>();
    r.had_subs = numbers(&now).collect();
    r.kept_subs = now;
}

/// The numbers of kept rides.
fn numbers(kept: &serde_json::Value) -> impl Iterator<Item = String> {
    (kept.as_array().into_iter().flatten()).filter_map(|r| r.get("id")?.as_str().map(str::to_owned))
}

/// `mine` with the rides another app on this computer has kept meanwhile
/// (`file`: the server's part of it, `had`: whatever was this app's own).
fn with_others(
    mut mine: serde_json::Value,
    file: Option<&serde_json::Value>,
    had: &HashSet<String>,
) -> serde_json::Value {
    let id = |r: &serde_json::Value| r.get("id")?.as_str().map(str::to_owned);
    let theirs = file.and_then(|f| f.as_array()).into_iter().flatten();
    let theirs = theirs.filter(|r| id(r).is_some_and(|i| !had.contains(&i)));
    if let Some(m) = mine.as_array_mut() {
        m.extend(theirs.cloned());
    }
    mine
}

/// The subscriptions kept on this device, by server.
fn all_subscribed(world: &World) -> serde_json::Map<String, serde_json::Value> {
    let store = world.get_resource::<PlannedSource>();
    let text = store
        .and_then(|s| s.subscribed)
        .and_then(|s| (s.load)(world));
    match text.map(|t| serde_json::from_str(&t)) {
        Some(Ok(serde_json::Value::Object(o))) => o,
        _ => Default::default(),
    }
}

/// [`model::SUBSCRIBE_COMMAND`].
pub(crate) fn subscribe(world: &mut World, key: u32, on: bool) -> Result<String, String> {
    if on && !world.resource::<ServerRides>().0.can_subscribe {
        return Err("this app keeps no subscriptions".into());
    }
    let said = world.resource_mut::<ServerRides>().0.subscribe(key, on)?;
    world.resource_mut::<Rides>().sub_ask.remove(&key);
    info!("{said}");
    Ok(said)
}

/// The rider is in this room: no line for its ride.
pub(crate) fn joined(world: &mut World, room: &str) {
    if let Some(mut p) = world.get_resource_mut::<ServerRides>() {
        p.0.joined_room(room);
    }
}

/// Drops what is over once it was seen, and keeps what changed.
fn keep_subscribed(world: &mut World) {
    if world.resource::<ServerRides>().0.has_subscriptions() {
        let page = is_page(menu_page(world)) && crate::room::in_room(world);
        let now = server_ms(world);
        let mut p = world.resource_mut::<ServerRides>();
        p.bypass_change_detection().0.tidy_subscriptions(page, now);
    }
    let now = world.resource::<ServerRides>().0.subscriptions();
    if world.resource::<Rides>().kept_subs == now {
        return;
    }
    world.resource_mut::<ServerRides>().set_changed();
    let mut r = world.resource_mut::<Rides>();
    r.kept_subs = now.clone();
    r.had_subs.extend(numbers(&now));
    let had = r.had_subs.clone();
    let store = world
        .get_resource::<PlannedSource>()
        .and_then(|s| s.subscribed);
    let (Some(store), Some(url)) = (store, join_info(world)) else {
        return;
    };
    let mut all = all_subscribed(world);
    let now = with_others(now, all.get(&url), &had);
    if now.as_array().is_some_and(Vec::is_empty) {
        all.remove(&url);
    } else {
        all.insert(url, now);
    }
    (store.save)(world, serde_json::Value::Object(all).to_string());
}

/// The computer's time (Unix ms).
fn computers_ms(world: &World) -> i64 {
    match world.get_resource::<PlannedSource>().and_then(|s| s.now) {
        Some(f) => f(world),
        None => (ocw_render::stamp::wall_unix_s() * 1000.0) as i64,
    }
}

/// The time by the server's clock, where it has said it (Unix ms).
pub(crate) fn server_ms(world: &World) -> i64 {
    let clock = world.resource::<Rides>().clock;
    clock.server_now(computers_ms(world))
}

/// The same to the minute.
fn minute(world: &World) -> i64 {
    let now = server_ms(world);
    now - now.rem_euclid(60_000)
}

fn random_bits() -> u64 {
    #[cfg(target_arch = "wasm32")]
    return (js_sys::Math::random() * u64::MAX as f64) as u64;
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::hash::BuildHasher;
        // (Its keys are the system's random numbers.)
        std::hash::RandomState::new().hash_one(0_u8)
    }
}

/// 0 – 1: so that not all apps ask in the same second.
fn jitter() -> f64 {
    random_bits() as f64 / u64::MAX as f64
}

/// The computer slept, or its clock was put right: nothing under way counts,
/// and what is seen is asked for at once.
fn follow_clock(world: &mut World, mut last: Local<Option<(f64, i64)>>) {
    let (app, wall) = (
        world
            .get_resource::<Time<Real>>()
            .map_or(0.0, |t| t.elapsed_secs_f64()),
        computers_ms(world),
    );
    let Some((app0, wall0)) = last.replace((app, wall)) else {
        return;
    };
    let by_app = app - app0;
    let off = (wall - wall0) - (by_app * 1000.0) as i64;
    if off.abs() <= CLOCK_JUMP_MS && by_app <= ASLEEP_S {
        return;
    }
    debug!("the computer's clock jumped: asking the server again");
    let mut r = world.resource_mut::<Rides>();
    (r.room, r.asked_s, r.inbox) = (None, None, None);
    r.next_ask.clear();
    r.sub_ask.clear();
    // Further: it slept, or was put forward; only the server knows. Back: no
    // sleep, and the server's time goes on.
    if off < -CLOCK_JUMP_MS && r.clock_said {
        r.clock = r.clock.moved(off);
    }
    crate::rooms::ask_now(world);
}

/// The time and its zone.
fn set_time(world: &mut World) {
    let now = minute(world);
    let zone = world
        .get_resource::<PlannedSource>()
        .and_then(|s| s.zone.clone())
        .unwrap_or_else(|| computers_zone(now));
    let mut p = world.resource_mut::<ServerRides>();
    (p.0.now, p.0.zone) = (now, zone);
}

/// The computer's time zone, by name where it is known.
fn computers_zone(now: i64) -> LocalZone {
    #[cfg(not(target_arch = "wasm32"))]
    let set = std::env::var("TZ")
        .ok()
        .map(|z| z.trim_start_matches(':').to_owned())
        .filter(|z| !z.is_empty());
    #[cfg(target_arch = "wasm32")]
    let set: Option<String> = None;
    let id = set.or_else(|| iana_time_zone::get_timezone().ok());
    LocalZone::new(id.as_deref(), ocw_render::media::local_offset_s, now)
}

/// Once a minute, and when the open rooms, the units or the page change.
fn tick(world: &mut World) {
    let units = crate::settings::units(world);
    let on_card = matches!(menu_page(world), Some(Page::Sub(sub::Page::PlannedRide(_))));
    let p = &world.resource::<ServerRides>().0;
    let rooms = &world.resource::<ServerRooms>().0;
    let new_minute = minute(world) != p.now;
    let new_rooms = (*rooms != p.rooms).then(|| rooms.clone());
    let forget = p.has_filed() && !on_card;
    if !new_minute && new_rooms.is_none() && !forget && p.units == units {
        return;
    }
    if new_minute {
        set_time(world);
    }
    let mut p = world.resource_mut::<ServerRides>();
    if let Some(r) = new_rooms {
        p.0.set_rooms(r);
    }
    if forget {
        p.0.forget_filed();
    }
    p.0.units = units;
    p.0.sort();
}

/// The start room asks for its calendar and its pages.
fn ask(world: &mut World, mut was_page: Local<bool>) {
    let now = crate::now(world);
    let late = {
        let r = world.resource::<Rides>();
        r.inbox.is_some() && r.asked_s.is_some_and(|t| now - t > NO_ANSWER_S)
    };
    if late {
        world.resource_mut::<Rides>().inbox = None;
        no_list(world, "no answer in time", false);
    }
    let page = is_page(menu_page(world));
    let opened = !std::mem::replace(&mut *was_page, page) && page;
    let wall = || {
        world
            .get_resource::<WorkshopState>()
            .and_then(|s| s.scene.as_ref())
            .is_some_and(|w| w.view().at_wall())
    };
    if !crate::room::in_room(world) || !(page || wall()) {
        return;
    }
    let r = world.resource::<Rides>();
    let every = match (opened, page) {
        (true, _) => REOPEN_S,
        (_, true) => ask_after(PAGE_EVERY_S, r.failed),
        _ => ask_after(WALL_EVERY_S, r.failed),
    };
    let on = matches!(r.url, Some(Some(_)));
    if on && r.inbox.is_none() && r.asked_s.is_none_or(|t| now - t >= every) {
        refresh(world);
    }
}

fn fetch(world: &World, url: String) -> Option<TextInbox> {
    let source = world.get_resource::<PlannedSource>().cloned()?;
    let inbox = TextInbox::default();
    (source.fetch)(url, inbox.clone());
    Some(inbox)
}

/// Starts a fetch of the list (a running one is left alone).
fn refresh(world: &mut World) {
    let now = crate::now(world);
    if world.resource::<Rides>().inbox.is_some() {
        return;
    }
    let url = join_info(world).and_then(|u| model::rides_url(&u));
    let inbox = url.and_then(|u| fetch(world, u));
    let mut r = world.resource_mut::<Rides>();
    (r.asked_s, r.inbox) = (Some(now), inbox);
}

fn no_list(world: &mut World, why: &str, unreadable: bool) {
    info!("the server's planned rides are not known: {why}");
    let mut r = world.resource_mut::<Rides>();
    r.failed = r.failed.saturating_add(1);
    world.resource_mut::<ServerRides>().0.no_answer(unreadable);
}

fn take(inbox: Option<&TextInbox>) -> Option<Result<(u16, String), String>> {
    inbox.and_then(|i| i.lock().ok()?.take())
}

/// The list's answer.
fn pump(world: &mut World) {
    let Some(got) = take(world.resource::<Rides>().inbox.as_ref()) else {
        return;
    };
    world.resource_mut::<Rides>().inbox = None;
    match got {
        Ok((200..=299, text)) => match model::parse(&text) {
            Ok(rides) => {
                set_time(world);
                debug!(rides = rides.len(), "the server's planned rides");
                world.resource_mut::<Rides>().failed = 0;
                let mut p = world.resource_mut::<ServerRides>();
                p.0.update(rides);
                // A moved ride's room says its new time.
                let moved: Vec<u32> = (p.0.rides().iter().map(|r| r.key))
                    .filter(|k| !p.0.has_said(*k))
                    .collect();
                let mut r = world.resource_mut::<Rides>();
                for k in &moved {
                    r.next_ask.remove(k);
                    r.sub_ask.remove(k);
                }
                keep(world, &text);
            }
            Err(e) => no_list(world, &e, true),
        },
        // An older server.
        Ok((404 | 410, _)) => {
            let mut r = world.resource_mut::<Rides>();
            r.failed = r.failed.saturating_add(1);
            world.resource_mut::<ServerRides>().0.no_calendar();
        }
        Ok((n, _)) => no_list(world, &format!("HTTP {n}"), false),
        Err(e) => no_list(world, &e, false),
    }
}

/// Keeps the list for a start without the network.
fn keep(world: &World, list: &str) {
    let (Some(s), Some(url)) = (world.get_resource::<PlannedSource>(), join_info(world)) else {
        return;
    };
    let at = world.resource::<ServerRides>().0.now;
    let text = serde_json::json!({"server": url, "at": at, "list": list}).to_string();
    (s.keep)(world, text);
}

/// The row of `menu` with the focus.
fn focused(menu: &Menu) -> Option<&Row> {
    let i = menu.shown_rows().get(menu.focus()).copied().flatten()?;
    menu.all_rows().get(i)
}

/// The ride whose card is seen: open, or beside the list for its focused row.
fn ride_seen(menu: &Menu) -> Option<u32> {
    match menu.page()? {
        Page::Sub(sub::Page::PlannedRide(k)) => Some(k),
        Page::Sub(p) if model::is_page(p) => match focused(menu)?.confirm {
            Some(Activate::Open(sub::Page::PlannedRide(k))) => Some(k),
            _ => None,
        },
        _ => None,
    }
}

/// The ride whose card is open on the screen, in the start room.
pub(crate) fn open_card(world: &World) -> Option<u32> {
    match menu_page(world)? {
        Page::Sub(sub::Page::PlannedRide(k)) if crate::room::in_room(world) => Some(k),
        _ => None,
    }
}

/// Asks when the room of the ride that is looked at opens.
fn ask_room(world: &mut World) {
    let now = crate::now(world);
    let seen = world
        .get_resource::<MenuState>()
        .and_then(|m| ride_seen(&m.menu));
    let card = open_card(world);
    let mut r = world.resource_mut::<Rides>();
    let Some(key) = seen else {
        r.rest = None;
        return;
    };
    if r.rest.is_none_or(|(k, _)| k != key) {
        r.rest = Some((key, now));
    }
    let rested = r.rest.is_some_and(|(_, t)| now - t >= REST_S);
    let due = r.next_ask.get(&key).is_none_or(|t| now >= *t);
    if !rested || !due || r.room.is_some() || !crate::room::in_room(world) {
        return;
    }
    let r = world.resource::<Rides>();
    let p = &world.resource::<ServerRides>().0;
    let counted = card == Some(key) && p.counts_me(key);
    let token = counted.then_some(r.token.as_str());
    let url = p
        .room_wanted(key)
        .and_then(|room| Some(poll_url(&join_info(world)?, room, token)));
    let Some(inbox) = url.and_then(|u| fetch(world, u)) else {
        return;
    };
    world.resource_mut::<Rides>().room = Some(Asked {
        key,
        inbox,
        since_s: now,
        counted,
    });
}

/// Asks for the room of a subscribed ride whose time has come: one at a time,
/// after the card's own question, and never as one who waits there. Off the
/// frame like every question ([`PlannedSource::fetch`]).
fn ask_subscribed(world: &mut World) {
    let p = &world.resource::<ServerRides>().0;
    if !p.tells || !p.has_subscriptions() || p.known == Known::Off {
        return;
    }
    let (now, server) = (crate::now(world), server_ms(world));
    let r = world.resource::<Rides>();
    let p = &world.resource::<ServerRides>().0;
    // Without its clock the server is asked once for the next ride: the
    // computer's may be hours off.
    let next = p.subscribed().first().copied().filter(|_| !r.clock_said);
    let mut new = Vec::new();
    let mut due = None;
    for key in p.subscribed() {
        match r.sub_ask.get(&key) {
            Some(t) if now >= *t => due = due.or(Some(key)),
            Some(_) => {}
            None => {
                let ms = if next == Some(key) && !p.sub_is_over(key) {
                    Some((jitter() * 5_000.0) as i64)
                } else {
                    p.subscribed_ask(key, true, server, jitter())
                };
                new.push((key, ms.map_or(f64::INFINITY, |ms| now + ms as f64 / 1000.0)));
            }
        }
    }
    let ask = due.filter(|_| r.room.is_none()).and_then(|key| {
        let url = poll_url(&join_info(world)?, &p.room_of(key)?, None);
        Some((key, fetch(world, url)?))
    });
    let mut r = world.resource_mut::<Rides>();
    r.sub_ask.extend(new);
    if let Some((key, inbox)) = ask {
        debug!("asking for the room of a subscribed ride");
        // (Until its answer; without one in time it is asked again later.)
        r.sub_ask.insert(key, now + NO_ROOM_ANSWER_S + 60.0);
        r.room = Some(Asked {
            key,
            inbox,
            since_s: now,
            counted: false,
        });
    }
}

fn pump_room(world: &mut World) {
    let now = crate::now(world);
    let Some(asked) = &world.resource::<Rides>().room else {
        return;
    };
    let (key, since, counted) = (asked.key, asked.since_s, asked.counted);
    let got = match take(Some(&asked.inbox)) {
        None if now - since <= NO_ROOM_ANSWER_S => return,
        None => Err("no answer in time".into()),
        Some(got) => got,
    };
    world.resource_mut::<Rides>().room = None;
    let (reply, full) = match got {
        Ok((status, text)) => {
            let full = JoinInfo::parse(&text).is_ok_and(|i| i.full);
            (Reply::from_http(status, &text, ""), full)
        }
        Err(e) => (Reply::network_error(&e), false),
    };
    if let Reply::Room(a) = &reply
        && a.now.is_some()
    {
        // (How long it was under way, by the app: the computer's clock may
        // have been put right meanwhile.)
        let received = computers_ms(world);
        let sent = received - ((now - since) * 1000.0) as i64;
        let mut r = world.resource_mut::<Rides>();
        r.clock = (r.clock).follow(ServerClock::from_answer(a.now, sent, received));
        r.clock_said = true;
        if minute(world) != world.resource::<ServerRides>().0.now {
            set_time(world);
        }
    }
    let server = server_ms(world);
    let mut p = world.resource_mut::<ServerRides>();
    p.0.room_said(key, &reply, full);
    let mut again = p.0.ask_again_ms(key, server, jitter()) as f64 / 1000.0;
    if p.0.counts_me(key) && !counted {
        // Asked beside the list, just before the card was opened.
        again = again.min(1.0);
    }
    let moved = p.0.disagrees(key);
    let sub = (p.0.is_subscribed(key)).then(|| p.0.subscribed_ask(key, false, server, jitter()));
    let mut r = world.resource_mut::<Rides>();
    r.next_ask.insert(key, now + again);
    if let Some(ms) = sub {
        let at = ms.map_or(f64::INFINITY, |ms| now + ms as f64 / 1000.0);
        r.sub_ask.insert(key, at);
    }
    if reply == Reply::Open {
        // It has just opened: the list of rooms has it.
        crate::rooms::ask_now(world);
    } else if moved && r.asked_s.is_none_or(|t| now - t > REOPEN_S) {
        // The list of rides has its new time.
        r.asked_s = None;
    }
}

/// The open card counts down, and joins when its ride's room is open: it
/// presses its *Join*, once.
fn follow_card(world: &mut World, mut wanted: Local<bool>, mut opened: Local<Option<u32>>) {
    let card = open_card(world);
    let (server, now) = (server_ms(world), crate::now(world));
    // (Every frame: nothing on the wall follows from it.)
    let mut p = world.resource_mut::<ServerRides>();
    let joins = p.bypass_change_detection().0.watch(card, server, now);
    let wants = p.0.wants_its_word();
    let mut r = world.resource_mut::<Rides>();
    r.joins_s = joins.then(|| r.joins_s.unwrap_or(now));
    // Do this after pump_room and watch: a list or subscription reply on
    // this very frame still belonged to the old page. Its next poll must
    // not delay the card's first counted request (and its countdown).
    let opening = std::mem::replace(&mut *opened, card) != card;
    let check_room = !std::mem::replace(&mut *wanted, wants) && wants;
    if (opening || check_room)
        && let Some(k) = card
    {
        r.next_ask.remove(&k);
    }
}

/// With the menu's input of this frame (`actions`): whether the open card
/// presses its *Join* now. Whatever the rider pressed comes first, so that
/// *Do not join* counts to the last moment.
pub(crate) fn joins_itself(world: &mut World, actions: &[Action]) -> bool {
    let Some(since) = world.get_resource::<Rides>().and_then(|r| r.joins_s) else {
        return false;
    };
    if open_card(world).is_none() || actions.iter().any(|a| !matches!(a, Action::Hover(_))) {
        return false;
    }
    let finger = world
        .get_resource::<Touches>()
        .is_some_and(|t| t.iter().next().is_some() || t.any_just_released());
    let mouse = world
        .get_resource::<ButtonInput<MouseButton>>()
        .is_some_and(|m| m.pressed(MouseButton::Left) || m.just_released(MouseButton::Left));
    let now = crate::now(world);
    if (finger || mouse) && now - since < PRESS_WAIT_S {
        return false;
    }
    world.resource_mut::<Rides>().joins_s = None;
    if !world.resource_mut::<ServerRides>().0.join_now() {
        return false;
    }
    info!("the planned ride's room is open: joining");
    world.resource_mut::<Rides>().question_s = Some(now + JOIN_QUIET_S);
    true
}

/// The question about the trainer has just come by itself: a press meant for
/// the card does not answer it.
pub(crate) fn question_just_came(world: &World) -> bool {
    menu_page(world) == Some(Page::NoTrainer)
        && world
            .get_resource::<Rides>()
            .and_then(|r| r.question_s)
            .is_some_and(|t| crate::now(world) < t)
}

/// *Do not join* and its opposite count in the frame of the press, not when
/// the console runs its lines. Whether `line` is one of them.
pub(crate) fn pressed_wait(world: &mut World, line: &str) -> bool {
    if let Some((key, on)) = subscribe_line(line) {
        if let Err(e) = subscribe(world, key, on) {
            debug!("{line}: {e}");
        }
        return true;
    }
    let on = match line.strip_prefix(WAIT_COMMAND).map(str::trim) {
        Some("on") => true,
        Some("off") => false,
        _ => return false,
    };
    if let Some(mut p) = world.get_resource_mut::<ServerRides>()
        && let Err(e) = p.0.join_by_itself(on)
    {
        debug!("{line}: {e}");
    }
    true
}

/// *Add to my calendar*.
fn file(world: &mut World, key: u32) -> Result<String, String> {
    let source = world.get_resource::<PlannedSource>().cloned();
    if source.and_then(|s| s.save).is_none() {
        return Err("this app saves no calendar files".into());
    }
    let info = join_info(world).unwrap_or_default();
    let host = ocw_client::public::host_of(&info).to_owned();
    let p = &world.resource::<ServerRides>().0;
    let (name, own) = p.own_file(key, &host).ok_or("no such ride")?;
    let (id, starts) = p
        .find(key)
        .map(|(r, _)| (r.id.clone(), r.starts))
        .unwrap_or_default();
    // The server's own file knows more, but is not waited for offline.
    let url = (p.known == Known::Here)
        .then(|| model::file_url(&info, &id))
        .flatten();
    match url.and_then(|u| fetch(world, u)) {
        Some(inbox) => {
            let since_s = crate::now(world);
            world.resource_mut::<Rides>().file = Some(Filing {
                key,
                starts,
                name,
                own,
                inbox,
                since_s,
            });
        }
        None => save(world, (key, starts), &name, &own),
    }
    Ok("saving the calendar file …".into())
}

fn pump_file(world: &mut World) {
    let now = crate::now(world);
    let Some(f) = &world.resource::<Rides>().file else {
        return;
    };
    let got = take(Some(&f.inbox));
    if got.is_none() && now - f.since_s < FILE_S {
        return;
    }
    let Some(f) = world.resource_mut::<Rides>().file.take() else {
        return;
    };
    let text = match got {
        Some(Ok((200..=299, t))) if readable_file(&t) => t,
        _ => f.own,
    };
    save(world, (f.key, f.starts), &f.name, &text);
}

fn save(world: &mut World, (key, starts): (u32, i64), name: &str, text: &str) {
    let Some(save) = world.get_resource::<PlannedSource>().and_then(|s| s.save) else {
        return;
    };
    let went = save(world, name, text);
    match &went {
        Ok(p) => info!("calendar file saved: {p}"),
        Err(e) => warn!("calendar file not saved: {e}"),
    }
    let mut p = world.resource_mut::<ServerRides>();
    p.0.file_went(key, starts, went);
}

/// Before the menu's input: a first row that has just come to the open card
/// in the place of another (*Join*, *Do not join*) is quiet for a moment.
pub(crate) fn prepare(world: &mut World) {
    let Some(page) = menu_page(world) else { return };
    let now = crate::now(world);
    let card = match page {
        Page::Sub(p @ sub::Page::PlannedRide(k)) => {
            let first = rows(world, p).into_iter().next();
            Some((k, first.map(|r| r.label).unwrap_or_default()))
        }
        _ => None,
    };
    let Some(mut r) = world.get_resource_mut::<Rides>() else {
        return;
    };
    if r.card == card {
        return;
    }
    let same = matches!((&r.card, &card), (Some((a, _)), Some((b, _))) if a == b);
    r.quiet_s = same.then_some(now + JOIN_QUIET_S);
    r.card = card;
}

pub(crate) fn join_just_came(world: &World) -> bool {
    matches!(menu_page(world), Some(Page::Sub(sub::Page::PlannedRide(_))))
        && world
            .get_resource::<Rides>()
            .and_then(|r| r.quiet_s)
            .is_some_and(|t| crate::now(world) < t)
}

/// The day the calendar beside the page follows: the chosen one, or the one
/// of the ride with the focus.
fn day_seen(world: &World, menu: &Menu) -> Option<i64> {
    match menu.page()? {
        Page::Sub(sub::Page::PlannedDay(d)) => Some(i64::from(d)),
        Page::Sub(sub::Page::PlannedDays) => match focused(menu)?.confirm {
            Some(Activate::Open(sub::Page::PlannedDay(d))) => Some(i64::from(d)),
            _ => None,
        },
        _ => world.resource::<ServerRides>().0.day_of(ride_seen(menu)?),
    }
}

/// Follows what the rider looks at.
fn look(world: &mut World) {
    let page = is_page(menu_page(world));
    let day = world
        .get_resource::<MenuState>()
        .filter(|_| page)
        .and_then(|m| day_seen(world, &m.menu));
    let r = world.resource::<Rides>();
    // (On a row without a day the month stays.)
    let day = if page { day.or(r.day) } else { None };
    if r.day != day || (!page && r.turned != 0) {
        let mut r = world.resource_mut::<Rides>();
        (r.day, r.turned) = (day, 0);
    }
}

/// The month beside the page; `None`: no page, the wall as it is.
fn month(world: &World) -> Option<(i32, u32)> {
    if !is_page(menu_page(world)) {
        return None;
    }
    let r = world.resource::<Rides>();
    let p = &world.resource::<ServerRides>().0;
    let (first, last) = p.months();
    Some(p.month(r.day, r.turned).clamp(first, last))
}

/// What the wall's calendar says, and whether its row has the focus.
fn follow_wall(world: &mut World, mut last: Local<Option<Option<(i32, u32)>>>) {
    let month = month(world);
    let focused = world
        .get_resource::<MenuState>()
        .is_some_and(|m| m.menu.focused_row() == Some(RoomRow::Planned));
    let new = (world.is_resource_changed::<ServerRides>() || *last != Some(month))
        .then(|| world.resource::<ServerRides>().0.sheet(month));
    *last = Some(month);
    let wall = &world.resource::<Wall>().calendar;
    let new = new.filter(|s| *s != wall.sheet);
    if new.is_none() && wall.focused == focused {
        return;
    }
    let mut wall = world.resource_mut::<Wall>();
    wall.calendar.focused = focused;
    if let Some(s) = new {
        wall.calendar.sheet = s;
    }
}

/// The second line of the list's row.
pub(crate) fn summary(world: &World) -> String {
    world
        .get_resource::<ServerRides>()
        .filter(|_| world.contains_resource::<PlannedSource>())
        .map(|r| r.0.summary())
        .unwrap_or_default()
}

/// The rows of the pages.
pub(crate) fn rows(world: &World, page: sub::Page) -> Vec<Row> {
    world
        .get_resource::<ServerRides>()
        .map(|r| r.0.rows(page))
        .unwrap_or_default()
}

fn list_row(l: RowLook) -> ListRow {
    ListRow {
        icon: l.icon,
        second: l.second,
        mark: l.mark,
        grey: l.grey,
    }
}

/// The rows of `menu`'s page as drawn.
fn drawn(p: &Planned, menu: &Menu) -> Vec<ListRow> {
    let Some(Page::Sub(page)) = menu.page() else {
        return Vec::new();
    };
    menu.shown_rows()
        .into_iter()
        .map(|r| {
            let row = r.and_then(|i| menu.all_rows().get(i));
            list_row(row.map(|r| p.look(page, r)).unwrap_or_default())
        })
        .collect()
}

fn title(p: &Planned, page: sub::Page) -> String {
    match page {
        sub::Page::PlannedDay(d) => p.day_title(d),
        sub::Page::PlannedRide(k) => p.card_title(k),
        _ => page.title().into(),
    }
}

/// The pages in the menu's view: the narrow panel of the start room's list,
/// and in a wide window beside a list the focused ride's card, beside a card
/// the list it is from.
pub(crate) fn dress(world: &World, menu: &Menu, view: &mut MenuView) {
    let Some(Page::Sub(page)) = menu.page().filter(|p| is_page(Some(*p))) else {
        return;
    };
    let Some(ServerRides(p)) = world.get_resource::<ServerRides>() else {
        return;
    };
    view.title = title(p, page);
    if let sub::Page::PlannedRide(key) = page {
        view.status = p.card_status(key);
        view.emphasis = p.big(key).into_iter().collect();
        view.text = p.wait_text(key);
        view.text.extend(p.card(key));
        let list = menu.under(&|p| crate::menu::sub_rows(world, p));
        if let Some(list) = list.filter(|l| is_page(l.page())) {
            let looks = drawn(p, &list);
            let (of, status) = match list.page() {
                Some(Page::Sub(q)) => (title(p, q), p.page_status(q)),
                _ => default(),
            };
            view.companion = Some(MenuCompanion {
                left: true,
                title: of,
                status,
                text: Vec::new(),
                rows: list
                    .labels()
                    .into_iter()
                    .zip(looks)
                    .enumerate()
                    .map(|(i, (label, row))| CompanionRow {
                        label,
                        row,
                        current: i == list.focus(),
                    })
                    .collect(),
                click: None,
            });
        }
    } else {
        view.status = p.page_status(page);
        if let Some(key) = ride_seen(menu) {
            let card = sub::Page::PlannedRide(key);
            view.companion = Some(MenuCompanion {
                left: false,
                title: p.card_title(key),
                status: p.card_status(key),
                text: p.card(key),
                rows: p
                    .rows(card)
                    .iter()
                    .map(|r| CompanionRow {
                        label: r.label.clone(),
                        row: list_row(p.look(card, r)),
                        current: false,
                    })
                    .collect(),
                click: Some(menu.focus()),
            });
        }
    }
    view.list = Some(drawn(p, menu));
    view.spots = spots(world);
}

/// A place of the calendar that can be pressed.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Spot {
    Day(i64),
    /// The month before or after.
    Turn(i32),
}

/// The calendar's places and where they are on its face.
fn places(s: &Sheet) -> Vec<(Spot, [f32; 4])> {
    let days = s.days.iter().enumerate().filter(|(_, d)| d.rides > 0);
    let mut out: Vec<_> = days
        .filter_map(|(i, d)| Some((Spot::Day(d.day), day_rect(s, i)?)))
        .collect();
    let [before, after] = arrow_rects();
    out.extend(s.arrows.0.then_some((Spot::Turn(-1), before)));
    out.extend(s.arrows.1.then_some((Spot::Turn(1), after)));
    out
}

/// The same in the window, where the camera stands still before the
/// calendar.
fn spots(world: &World) -> Vec<MenuSpot> {
    let (Some(s), Some(v), Some(wall)) = (
        world.get_resource::<WorkshopState>(),
        world.get_resource::<WorkshopView>(),
        world.get_resource::<Wall>(),
    ) else {
        return Vec::new();
    };
    let Some(scene) = s.scene.as_ref().filter(|w| w.view() == View::Planned) else {
        return Vec::new();
    };
    if !v.open || v.moving || v.calendar.is_none() || scene.aspect < SPOTS_MIN_ASPECT {
        return Vec::new();
    }
    let pose = Pose {
        eye: v.eye,
        target: v.target,
        fov: v.fov_y,
    };
    let layout = ocw_assets::workshop::layout(v.bikes.len());
    let day = world.resource::<Rides>().day;
    places(&wall.calendar.sheet)
        .into_iter()
        .filter_map(|(spot, at)| {
            Some(MenuSpot {
                rect: in_window(&pose, scene.aspect, &layout, at)?,
                ring: matches!(spot, Spot::Day(d) if Some(d) == day),
            })
        })
        .collect()
}

/// A part of the calendar's face (its shares) in the window (shares of it).
fn in_window(
    pose: &Pose,
    aspect: f32,
    layout: &ocw_assets::workshop::Layout,
    [l, t, r, b]: [f32; 4],
) -> Option<[f32; 4]> {
    let mut out = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for (x, y) in [(l, t), (r, t), (r, b), (l, b)] {
        let n = pose.project(aspect, on_face(layout, x, y))?;
        let (x, y) = ((n.x + 1.0) * 0.5, (1.0 - n.y) * 0.5);
        out = [out[0].min(x), out[1].min(y), out[2].max(x), out[3].max(y)];
    }
    Some(out)
}

/// Whether the page hides its calendar: in a narrow window the list lies
/// over the half of it, and *Choose a day* leads to the days.
pub(crate) fn hides_calendar(scene: Option<&WorkshopState>) -> bool {
    scene
        .and_then(|s| s.scene.as_ref())
        .is_some_and(|w| w.view() == View::Planned && w.aspect < SPOTS_MIN_ASPECT)
}

/// A place was pressed: a day's page, or the calendar turns.
pub(crate) fn press(world: &mut World, i: usize) -> Option<Action> {
    let sheet = world.get_resource::<Wall>()?.calendar.sheet.clone();
    match places(&sheet).get(i)?.0 {
        Spot::Day(d) => Some(Action::OpenSub(sub::Page::PlannedDay(
            i32::try_from(d).ok()?,
        ))),
        Spot::Turn(n) => {
            // From the month that is shown.
            let p = &world.resource::<ServerRides>().0;
            let day = world.resource::<Rides>().day;
            let (y, m) = month(world)?;
            let (y0, m0) = p.month(day, 0);
            let turned = (y - y0) * 12 + m as i32 - m0 as i32 + n;
            world.resource_mut::<Rides>().turned = turned;
            None
        }
    }
}
