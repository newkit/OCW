//! The start room's *Planned rides* in both apps (spec 3.2.8 stage 7): the
//! questions to the server and what the pages, the row and the calendar on
//! the wall show of [`ocw_client::menu::planned`].
//!
//! Asked for like the open rooms ([`crate::rooms`]): every 30 s with one of
//! the pages open, every 60 s with only the wall in sight, less often while
//! the server does not answer, never in a ride, and nobody with
//! `net.public_server` off. The ride whose card is seen is asked for once a
//! minute more: when its room opens.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::menu::model::{Action, Menu, Page};
use ocw_client::menu::open_rooms::{PAGE_EVERY_S, RowLook, WALL_EVERY_S, ask_after};
use ocw_client::menu::pages::{self as sub, Activate, Row};
use ocw_client::menu::planned::{self as model, ASK_COMMAND, FILE_COMMAND, Known, Planned};
use ocw_client::menu::planned_file::readable_file;
use ocw_client::menu::planned_time::LocalZone;
use ocw_client::menu::room::RoomRow;
use ocw_client::room_wait::{Reply, poll_url};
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
/// When a ride's room opens is asked for again after this (s), for a ride
/// that had the focus this long.
const ROOM_EVERY_S: f64 = 60.0;
const REST_S: f64 = 0.6;
/// How long *Join* that came by itself takes no press (s), as a room's.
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
    /// The time (Unix ms) and the time zone; `None`: the computer's.
    pub now: Option<fn(&World) -> i64>,
    pub zone: Option<LocalZone>,
}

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

/// The fetches under way and what the rider looks at.
#[derive(Resource, Default)]
struct Rides {
    inbox: Option<TextInbox>,
    asked_s: Option<f64>,
    /// Tries without a list since the last one.
    failed: u32,
    /// The join info of the server asked (the outer `None`: not looked yet).
    url: Option<Option<String>>,
    /// The ride whose room was asked for, and when each was.
    room: Option<(u32, TextInbox, f64)>,
    rooms_asked: HashMap<u32, f64>,
    /// The ride with the focus, since when.
    rest: Option<(u32, f64)>,
    file: Option<Filing>,
    /// The open card, whether it had *Join*, and until when that is quiet.
    card: Option<(u32, bool)>,
    quiet_s: Option<f64>,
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
                tick,
                ask,
                pump,
                ask_room,
                pump_room,
                pump_file,
                look,
                follow_wall,
            )
                .chain()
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
        ..default()
    };
    set_time(world);
    let mut p = world.resource_mut::<ServerRides>();
    p.0.can_file = source.save.is_some();
    p.0.reset(url.is_some());
    if let Some((rides, at)) = kept {
        p.0.kept(rides, at);
    }
}

/// The time to the minute (Unix ms).
fn minute(world: &World) -> i64 {
    let set = world.get_resource::<PlannedSource>().and_then(|s| s.now);
    let now = match set {
        Some(f) => f(world),
        None => (ocw_render::stamp::wall_unix_s() * 1000.0) as i64,
    };
    now - now.rem_euclid(60_000)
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
        p.0.rooms = r;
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
                world.resource_mut::<ServerRides>().0.update(rides);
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

/// Asks when the room of the ride that is looked at opens.
fn ask_room(world: &mut World) {
    let now = crate::now(world);
    let seen = world
        .get_resource::<MenuState>()
        .and_then(|m| ride_seen(&m.menu));
    let mut r = world.resource_mut::<Rides>();
    let Some(key) = seen else {
        r.rest = None;
        return;
    };
    if r.rest.is_none_or(|(k, _)| k != key) {
        r.rest = Some((key, now));
    }
    let rested = r.rest.is_some_and(|(_, t)| now - t >= REST_S);
    let recent = r
        .rooms_asked
        .get(&key)
        .is_some_and(|t| now - t < ROOM_EVERY_S);
    if !rested || recent || r.room.is_some() || !crate::room::in_room(world) {
        return;
    }
    let room = world.resource::<ServerRides>().0.room_wanted(key);
    let url = room.and_then(|room| Some(poll_url(&join_info(world)?, room, None)));
    let Some(inbox) = url.and_then(|u| fetch(world, u)) else {
        return;
    };
    let mut r = world.resource_mut::<Rides>();
    r.room = Some((key, inbox, now));
    r.rooms_asked.insert(key, now);
}

fn pump_room(world: &mut World) {
    let now = crate::now(world);
    let Some((key, inbox, since)) = &world.resource::<Rides>().room else {
        return;
    };
    let (key, late) = (*key, now - since > NO_ANSWER_S);
    let got = take(Some(inbox));
    if got.is_none() && !late {
        return;
    }
    world.resource_mut::<Rides>().room = None;
    let Some(Ok((status, text))) = got else {
        return;
    };
    let reply = Reply::from_http(status, &text, "");
    if reply == Reply::Open {
        // It has just opened: the list of rooms has it.
        crate::rooms::ask_now(world);
        return;
    }
    world.resource_mut::<ServerRides>().0.room_said(key, &reply);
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

/// Before the menu's input: *Join* that has just come to the open card is
/// quiet for a moment.
pub(crate) fn prepare(world: &mut World) {
    let Some(page) = menu_page(world) else { return };
    let now = crate::now(world);
    let card = match page {
        Page::Sub(sub::Page::PlannedRide(k)) => world
            .get_resource::<ServerRides>()
            .map(|r| (k, r.0.can_join(k))),
        _ => None,
    };
    let Some(mut r) = world.get_resource_mut::<Rides>() else {
        return;
    };
    if r.card == card {
        return;
    }
    match (r.card, card) {
        (Some((a, false)), Some((b, true))) if a == b => r.quiet_s = Some(now + JOIN_QUIET_S),
        (_, Some((_, true))) => {}
        _ => r.quiet_s = None,
    }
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
        view.text = p.card(key);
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
