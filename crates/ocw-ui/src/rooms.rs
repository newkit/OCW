//! The rooms of the app's server for World → *Where to ride*, in both apps
//! (spec 3.2.1 *Riding with others at a place*): a place picked there with
//! a room open near it offers *Ride here with others*
//! ([`ocw_client::menu::rooms`]).
//!
//! The server's join info is fetched in the background when a page that
//! picks places opens and every [`REFRESH_S`] while it is open; the pages
//! never wait for it, and without an answer (offline, no server) they are
//! as without rooms. `room.join ID LAT LON` – what the row runs – asks for
//! that room once more and joins it through the app ([`RoomsSource`]: the
//! desktop's join, the browser's page of the room), the rider starting at
//! the picked place; the room ridden now is not joined again: the server
//! moves the rider there. Whatever does not work is said and the menu
//! comes back at the pick with the ride alone ([`failed`]).
//!
//! The start room (spec 3.2.8 stage 5) shows the same rooms on its wall and
//! its page *Open rooms* ([`crate::open_rooms::ServerRooms`]): asked for
//! every 30 s with the page open and every 60 s with only the board in
//! sight, less often while the server does not answer, and never in a ride
//! for them ([`ask_in_room`]). `room.join ID` from there starts where the
//! room does; `net.public_server` off asks nobody.

use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::menu::model::{Action, Page as MenuPage};
use ocw_client::menu::open_rooms::{ASK_COMMAND, PAGE_EVERY_S, WALL_EVERY_S, ask_after};
use ocw_client::menu::pages::Page;
use ocw_client::menu::rooms::{JOIN_COMMAND, MAIN_NAME, NotJoined, is_main, still_open};
use ocw_client::menu::streamed::PickPlace;
use ocw_client::public::{JoinInfo, MAIN_ROOM};
use ocw_client::room_wait::poll_url;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_worldstore::world_list::StartAt;

use crate::menu::MenuState;
use crate::open_rooms::{ServerRooms, Wall, follow_wall, is_page};
use crate::world_list::{StreamedWorldsMenu, say};

/// While a page that picks places is open the rooms are asked for again
/// this often (s): one small file.
pub const REFRESH_S: f64 = 30.0;
/// Opening the page asks again when the last ask is older than this (s).
const REOPEN_S: f64 = 5.0;
/// Rooms known longer than this are not shown when the page opens (s).
const STALE_S: f64 = 60.0;
/// An answer that takes longer does not come (s; the apps' own limit is
/// shorter).
const NO_ANSWER_S: f64 = 20.0;
/// How long an open card takes no Enter, A or tap on *Join* that has just
/// come to it (s): a second press on *Try again*, which stood there, must
/// not start a ride.
const JOIN_QUIET_S: f64 = 0.6;
/// The roads round the new place come within this long (s).
const ROADS_S: f64 = 30.0;
/// [`menu_is_gone`]: frames without the menu, and the longest wait for it
/// to close (s).
const CLOSED_FRAMES: u32 = 3;
const CLOSES_S: f64 = 1.0;

/// Where a fetch puts its answer: the HTTP status and the text, or why
/// there is none.
pub type TextInbox = Arc<Mutex<Option<Result<(u16, String), String>>>>;

/// Starts a GET of the URL; the answer goes to the inbox.
pub type FetchTextFn = dyn Fn(String, TextInbox) + Send + Sync;

/// Gives the URL of the join info of the server the app uses.
pub type UrlFn = dyn Fn(&World) -> Option<String> + Send + Sync;

/// A room to join: from a picked place, or as it starts.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomJoin {
    pub room: String,
    /// The picked place; `None`: where the room starts.
    pub at: Option<(f64, f64)>,
    /// Its join info, just fetched.
    pub info: JoinInfo,
    /// The ride alone there (`world.open`'s world and start).
    pub alone: Option<(String, Option<StartAt>)>,
}

/// The app's side of the rooms.
#[derive(Resource, Clone)]
pub struct RoomsSource {
    /// The join info of the server the app uses (`None`: none).
    pub url: Arc<UrlFn>,
    pub fetch: Arc<FetchTextFn>,
    /// Joins the room.
    pub join: fn(&mut World, &RoomJoin) -> Result<String, String>,
    /// How the last [`Self::join`] went (`None`: under way).
    pub joined: fn(&World) -> Option<Result<(), String>>,
    /// The room of the server at this URL ridden in now.
    pub riding: fn(&World, &str) -> Option<String>,
    /// Loads the roads round (lat, lon) into the ride; whether they are
    /// there.
    pub roads_ready: fn(&mut World, f64, f64) -> bool,
}

/// What a `room.join` waits for.
enum Step {
    /// The room's join info.
    Asked(TextInbox),
    /// The app's join.
    Joining,
    /// The roads round the new place, since (s).
    Roads(f64),
}

/// The `room.join` under way.
struct Joining {
    room: String,
    name: String,
    at: Option<(f64, f64)>,
    alone: Option<(String, Option<StartAt>)>,
    step: Step,
    /// Since when (s), and the frames the menu has been closed since
    /// ([`menu_is_gone`]).
    since_s: f64,
    closed_frames: u32,
}

/// The fetches and the join under way.
#[derive(Resource, Default)]
struct Rooms {
    inbox: Option<TextInbox>,
    asked_s: Option<f64>,
    got_s: Option<f64>,
    /// Tries without an answer since the last one.
    failed: u32,
    /// The server asked ([`follow_url`]; the outer `None`: not looked yet).
    url: Option<Option<String>>,
    joining: Option<Joining>,
    /// Until when *Join* is quiet ([`JOIN_QUIET_S`]).
    join_quiet_s: Option<f64>,
}

/// Whether *Join* has only just come to the open card.
pub(crate) fn join_just_came(world: &World) -> bool {
    world
        .get_resource::<Rooms>()
        .and_then(|r| r.join_quiet_s)
        .is_some_and(|t| crate::now(world) < t)
}

/// Whether the open page is a room's card with *Join*.
fn card_has_join(world: &World) -> Option<bool> {
    match world.get_resource::<MenuState>()?.menu.page() {
        Some(MenuPage::Sub(Page::OpenRoom(key))) => {
            Some(world.resource::<ServerRooms>().0.can_join(key))
        }
        _ => None,
    }
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<Rooms>()
        .init_resource::<ServerRooms>()
        .init_resource::<Wall>()
        .add_systems(
            Update,
            (
                follow_url,
                ask_on_page,
                ask_in_room,
                pump,
                drive,
                follow_wall,
            )
                .chain(),
        )
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(ASK_COMMAND).about("Ask the public server for its open rooms now"),
            |world, _| {
                let on = world
                    .get_resource::<RoomsSource>()
                    .cloned()
                    .is_some_and(|s| (s.url)(world).is_some());
                if !on {
                    return Err("this app uses no server".into());
                }
                world.resource_mut::<ServerRooms>().0.try_again();
                refresh(world);
                Ok("asking the server …".into())
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(JOIN_COMMAND)
                .about("Join the server's room ID, starting at LAT LON or where the room does")
                .arg(Arg::new("room").required(true))
                .arg(Arg::new("lat").requires("lon").allow_negative_numbers(true))
                .arg(Arg::new("lon").allow_negative_numbers(true)),
            |world, m| {
                let num = |k: &str| -> Result<Option<f64>, String> {
                    m.get_one::<String>(k)
                        .map(|v| v.parse::<f64>().map_err(|_| format!("{k}: not a number")))
                        .transpose()
                };
                let room = m.get_one::<String>("room").cloned().unwrap_or_default();
                let at = num("lat")?.zip(num("lon")?);
                join(world, &room, at).inspect_err(|e| not_started(world, e.clone()))
            },
        ));
}

/// Whether a page is open that rides from places.
fn on_pages(world: &World) -> bool {
    matches!(
        world.get_resource::<MenuState>().and_then(|m| m.menu.page()),
        Some(MenuPage::Sub(p))
            if p.is_place_page() || ocw_client::menu::where_to_ride::is_page(p)
    )
}

/// The server changed (`net.public_server`): nothing known of the other one
/// is left, its answer on the way is not read.
fn follow_url(world: &mut World) {
    let Some(source) = world.get_resource::<RoomsSource>().cloned() else {
        return;
    };
    let url = (source.url)(world);
    if world.resource::<Rooms>().url.as_ref() == Some(&url) {
        return;
    }
    let first = world.resource::<Rooms>().url.is_none();
    world.resource_mut::<ServerRooms>().0.reset(url.is_some());
    let mut r = world.resource_mut::<Rooms>();
    r.url = Some(url);
    if !first {
        (r.inbox, r.asked_s, r.got_s, r.failed) = (None, None, None, 0);
        forget(world);
    }
}

/// The start room asks for its board and its pages, and gives up on an
/// answer that does not come.
fn ask_in_room(world: &mut World, mut was_page: Local<bool>, mut was_seen: Local<bool>) {
    let now = crate::now(world);
    let late = {
        let r = world.resource::<Rooms>();
        r.inbox.is_some() && r.asked_s.is_some_and(|t| now - t > NO_ANSWER_S)
    };
    if late {
        no_answer(world, "no answer in time");
    }
    let page = is_page(
        world
            .get_resource::<MenuState>()
            .and_then(|m| m.menu.page()),
    );
    // A planned ride's card has *Join* while its room is open.
    let page = page || {
        let open = world.get_resource::<MenuState>();
        crate::planned::is_page(open.and_then(|m| m.menu.page()))
    };
    let opened = !std::mem::replace(&mut *was_page, page) && page;
    let wall = || {
        world
            .get_resource::<crate::workshop::WorkshopState>()
            .and_then(|s| s.scene.as_ref())
            .is_some_and(|w| w.view().at_wall())
    };
    let seen = crate::room::in_room(world) && (page || wall());
    let back = !std::mem::replace(&mut *was_seen, seen) && seen;
    if !seen {
        return;
    }
    // Back from a ride or the bikes: an old list is not today's.
    if back && (world.resource::<Rooms>().got_s).is_some_and(|t| now - t > STALE_S) {
        world.resource_mut::<ServerRooms>().0.outdated();
    }
    let r = world.resource::<Rooms>();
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

/// The server did not answer the last question.
fn no_answer(world: &mut World, why: &str) {
    info!("the server's rooms are not known: {why}");
    let mut r = world.resource_mut::<Rooms>();
    r.inbox = None;
    r.failed = r.failed.saturating_add(1);
    world.resource_mut::<ServerRooms>().0.no_answer();
    forget(world);
}

/// "14:32", the computer's time.
fn clock() -> String {
    let now = ocw_render::stamp::wall_unix_s() as i64;
    let s = (now + i64::from(ocw_render::media::local_offset_s(now))).rem_euclid(86_400);
    format!("{:02}:{:02}", s / 3600, s / 60 % 60)
}

/// Starts a fetch of the join info (a running one is left alone).
fn refresh(world: &mut World) {
    let Some(source) = world.get_resource::<RoomsSource>().cloned() else {
        return;
    };
    let now = crate::now(world);
    let Some(url) = (source.url)(world) else {
        world.resource_mut::<Rooms>().asked_s = Some(now);
        forget(world);
        return;
    };
    let mut rooms = world.resource_mut::<Rooms>();
    rooms.asked_s = Some(now);
    if rooms.inbox.is_some() {
        return;
    }
    let inbox = TextInbox::default();
    rooms.inbox = Some(inbox.clone());
    (source.fetch)(url, inbox);
}

/// Asks for the rooms at the next chance (a planned ride's has opened).
pub(crate) fn ask_now(world: &mut World) {
    world.resource_mut::<Rooms>().asked_s = None;
}

/// No rooms are known.
fn forget(world: &mut World) {
    let menu = world.resource::<StreamedWorldsMenu>();
    if menu.0.rooms.info.is_some() {
        world.resource_mut::<StreamedWorldsMenu>().0.rooms.info = None;
    }
}

/// The pages ask for the rooms when they open and while they are open, and
/// know the room ridden now.
fn ask_on_page(world: &mut World, mut was_shown: Local<bool>) {
    let shown = on_pages(world);
    let opened = !std::mem::replace(&mut *was_shown, shown) && shown;
    if !shown {
        return;
    }
    let Some(source) = world.get_resource::<RoomsSource>().cloned() else {
        return;
    };
    let now = crate::now(world);
    let (asked, got) = {
        let r = world.resource::<Rooms>();
        (r.asked_s, r.got_s)
    };
    if opened && got.is_none_or(|t| now - t > STALE_S) {
        forget(world);
    }
    let every = if opened { REOPEN_S } else { REFRESH_S };
    if asked.is_none_or(|t| now - t >= every) {
        refresh(world);
    }
    let riding = (source.url)(world).and_then(|u| (source.riding)(world, &u));
    if world.resource::<StreamedWorldsMenu>().0.rooms.riding != riding {
        world.resource_mut::<StreamedWorldsMenu>().0.rooms.riding = riding;
    }
}

/// The fetch's answer; no answer or none that reads: no rooms.
fn pump(world: &mut World) {
    let got = world
        .resource::<Rooms>()
        .inbox
        .as_ref()
        .and_then(|i| i.lock().ok()?.take());
    let Some(got) = got else {
        return;
    };
    let now = crate::now(world);
    world.resource_mut::<Rooms>().inbox = None;
    let info = got.and_then(|(status, text)| {
        if (200..300).contains(&status) {
            JoinInfo::parse(&text)
        } else {
            Err(format!("HTTP {status}"))
        }
    });
    match info {
        Ok(i) => {
            debug!(rooms = i.rooms.len(), "the server's rooms");
            let mut r = world.resource_mut::<Rooms>();
            (r.got_s, r.failed) = (Some(now), 0);
            let had = card_has_join(world);
            world.resource_mut::<ServerRooms>().0.update(&i, clock());
            if had == Some(false) && card_has_join(world) == Some(true) {
                world.resource_mut::<Rooms>().join_quiet_s = Some(now + JOIN_QUIET_S);
            }
            if world.resource::<StreamedWorldsMenu>().0.rooms.info.as_ref() != Some(&i) {
                world.resource_mut::<StreamedWorldsMenu>().0.rooms.info = Some(i);
            }
        }
        Err(e) => no_answer(world, &e),
    }
}

/// `room.join`: rides in `room` from the road nearest the place `at`, or
/// from the room's own start.
pub fn join(world: &mut World, room: &str, at: Option<(f64, f64)>) -> Result<String, String> {
    if at.is_some_and(|(lat, lon)| {
        !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon)
    }) {
        return Err(format!("{JOIN_COMMAND}: LAT LON in degrees"));
    }
    let room = if is_main(room) { MAIN_ROOM } else { room };
    if !is_main(room) {
        ocw_protocol::join::check_room_id(room)?;
    }
    let source = world
        .get_resource::<RoomsSource>()
        .cloned()
        .ok_or("this app has no server with rooms")?;
    let url = (source.url)(world).ok_or("this app uses no server")?;
    if world.resource::<Rooms>().joining.is_some() {
        return Err("already joining a ride".into());
    }
    let alone = match at {
        Some((lat, lon)) => {
            let pick = crate::start_pick::pick_at(world, lat, lon);
            let PickPlace::Built { spec, start, .. } = &pick.place else {
                return Err(pick.bar_text(crate::settings::units(world)));
            };
            Some((spec.clone(), *start))
        }
        None => None,
    };
    let known = world
        .resource::<ServerRooms>()
        .0
        .name(room)
        .map(str::to_owned);
    let name = if let Some(n) = known {
        n
    } else {
        let mut menu = world.resource_mut::<StreamedWorldsMenu>();
        menu.0.rooms.failed = None;
        menu.0
            .rooms
            .info
            .as_ref()
            .and_then(|i| i.open_rooms().into_iter().find(|r| r.id == room))
            .map_or_else(
                || {
                    if is_main(room) {
                        MAIN_NAME.into()
                    } else {
                        room.to_owned()
                    }
                },
                |r| r.name(),
            )
    };
    let riding = (source.riding)(world, &url).as_deref() == Some(room);
    if riding && at.is_none() {
        return Err(format!("you ride in {name} already"));
    }
    let (step, said) = if let Some((lat, lon)) = at.filter(|_| riding) {
        // The ride goes on in the room it is in: only the place changes.
        crate::client(world)
            .ok_or("no ride")?
            .restart_at_message(lat, lon)?;
        (
            Step::Roads(crate::now(world)),
            "riding on from the picked place …".to_owned(),
        )
    } else {
        let inbox = TextInbox::default();
        (source.fetch)(poll_url(&url, room, None), inbox.clone());
        (Step::Asked(inbox), format!("joining {name} …"))
    };
    info!(room, ?at, "ride with others");
    if !crate::room::in_room(world) {
        say(world, said.clone());
    }
    world.resource_mut::<Rooms>().joining = Some(Joining {
        room: room.to_owned(),
        name,
        at,
        alone,
        step,
        since_s: crate::now(world),
        closed_frames: 0,
    });
    Ok(said)
}

/// Why a room was not joined: the start room's page, or a line in the ride.
fn not_started(world: &mut World, why: String) {
    if crate::room::in_room(world) {
        crate::room::failed(world, why);
    } else {
        say(world, why);
    }
}

/// The room whose join is on its way to the app's own ([`RoomsSource::join`]):
/// its name for the loading strip.
pub fn asking(world: &World) -> Option<String> {
    let j = world.get_resource::<Rooms>()?.joining.as_ref()?;
    matches!(j.step, Step::Asked(_)).then(|| j.name.clone())
}

/// The rider cancels: no join goes on.
pub fn cancel(world: &mut World) {
    if let Some(mut r) = world.get_resource_mut::<Rooms>() {
        r.joining = None;
    }
}

/// Whether the menu the row was chosen in has closed and what follows from
/// it is done: the closing menu forgets the picked place
/// (`crate::start_pick`), up to a frame later. A menu that stays open (the
/// console's `room.join`) is not waited for longer than [`CLOSES_S`].
fn menu_is_gone(world: &World, j: &mut Joining) -> bool {
    if j.closed_frames >= CLOSED_FRAMES {
        return true;
    }
    let open = world
        .get_resource::<MenuState>()
        .is_some_and(|m| m.menu.on_a_page());
    if open {
        return crate::now(world) - j.since_s > CLOSES_S;
    }
    j.closed_frames += 1;
    j.closed_frames >= CLOSED_FRAMES
}

/// Each frame: the join under way goes on.
fn drive(world: &mut World) {
    let Some(mut j) = world.resource_mut::<Rooms>().joining.take() else {
        return;
    };
    if !menu_is_gone(world, &mut j) {
        world.resource_mut::<Rooms>().joining = Some(j);
        return;
    }
    let Some(source) = world.get_resource::<RoomsSource>().cloned() else {
        return;
    };
    let now = crate::now(world);
    match &j.step {
        Step::Asked(inbox) => {
            if let Some(got) = inbox.lock().ok().and_then(|mut g| g.take()) {
                let open = got
                    .map_err(|e| format!("the server did not answer ({e})"))
                    .and_then(|(status, text)| still_open(&j.room, &j.name, false, status, &text));
                let went = open.and_then(|info| {
                    (source.join)(
                        world,
                        &RoomJoin {
                            room: j.room.clone(),
                            at: j.at,
                            info,
                            alone: j.alone.clone(),
                        },
                    )
                });
                match went {
                    Ok(m) => {
                        info!("{m}");
                        j.step = Step::Joining;
                    }
                    Err(e) => return failed(world, &j, e),
                }
            }
        }
        Step::Joining => match (source.joined)(world) {
            None => {}
            Some(Ok(())) => return,
            Some(Err(e)) => return failed(world, &j, e),
        },
        Step::Roads(since) => {
            let Some((lat, lon)) = j.at else { return };
            if (source.roads_ready)(world, lat, lon) {
                let msg = crate::client(world)
                    .ok_or_else(|| "no ride".to_owned())
                    .and_then(|c| c.restart_at_message(lat, lon));
                match msg {
                    Ok(m) => {
                        crate::send(world, m);
                    }
                    Err(e) => say(world, e),
                }
                return;
            }
            if now - since > ROADS_S {
                say(
                    world,
                    "the roads there did not load: you ride on where you are",
                );
                return;
            }
        }
    }
    world.resource_mut::<Rooms>().joining = Some(j);
}

/// The room was not joined: said on the screen, and the menu comes back at
/// the picked place with the reason and the ride alone.
fn failed(world: &mut World, j: &Joining, why: String) {
    warn!(room = %j.room, "not joined: {why}");
    // The list is asked for again at once.
    let Some((lat, lon)) = j.at else {
        world.resource_mut::<Rooms>().asked_s = None;
        return not_started(world, why);
    };
    say(world, why.clone());
    {
        let rooms = &mut world.resource_mut::<StreamedWorldsMenu>().0.rooms;
        rooms.failed = Some(NotJoined { lat, lon, why });
        // Not offered again before the server says so.
        if let Some(i) = rooms.info.as_mut() {
            if is_main(&j.room) {
                i.full = true;
            }
            i.rooms.retain(|r| r.id != j.room);
        }
    }
    world.resource_mut::<Rooms>().asked_s = Some(crate::now(world));
    crate::start_pick::pick_at(world, lat, lon);
    if let Some(mut m) = world.get_resource_mut::<MenuState>()
        && m.menu.page() != Some(MenuPage::Sub(Page::Worlds))
    {
        m.queue(Action::OpenSub(Page::Worlds));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_client::client::ClientCore;
    use ocw_client::menu::rooms::{ALONE, WITH_OTHERS};
    use ocw_client::menu::streamed::RIDE_FROM_HERE;
    use ocw_protocol::v1::client_message::Msg as C;
    use ocw_render::console::{ConsoleCorePlugin, ConsoleState};
    use ocw_render::menu::MenuView;
    use ocw_world::geo::{Projection, UtmFrame, UtmZone};
    use std::collections::HashMap;

    const URL: &str = "https://ride.invalid/join.json";
    const TUESDAY: &str = "https://ride.invalid/join.json?room=tuesday";

    /// The answers by URL, and what was asked.
    type Answers = (HashMap<String, (u16, String)>, Vec<String>);

    /// What the server answers now, and what was asked.
    #[derive(Resource, Clone, Default)]
    struct Server(Arc<Mutex<Answers>>);

    impl Server {
        fn answers(&self, url: &str, status: u16, body: String) {
            self.0.lock().unwrap().0.insert(url.into(), (status, body));
        }
        fn offline(&self) {
            self.0.lock().unwrap().0.clear();
        }
        fn asked(&self, url: &str) -> usize {
            let g = self.0.lock().unwrap();
            g.1.iter().filter(|u| *u == url).count()
        }
    }

    #[derive(Resource, Default)]
    struct Did {
        joined: Vec<RoomJoin>,
        opened: Vec<String>,
        sent: Vec<Vec<u8>>,
        riding: Option<String>,
    }

    #[derive(Resource)]
    struct TestClient(ClientCore);

    fn frame() -> UtmFrame {
        UtmFrame {
            zone: UtmZone::parse("32N").unwrap(),
            easting0: 454_000.0,
            northing0: 5_414_000.0,
        }
    }

    /// The place picked: 1.4 km from the zone's origin.
    fn here() -> (f64, f64) {
        frame().unproject([1380.0, 300.0])
    }

    fn info(room: Option<&str>, riders: usize, full: bool) -> String {
        let (lat, lon) = frame().unproject([1380.0, 1500.0]);
        let mut one = serde_json::json!({
            "world": "grid/32n", "world_grid_version": "v1",
            "start": {"lat": lat, "lon": lon},
            "riders": riders, "full": full, "any_start": true,
        });
        let mut top = serde_json::json!({
            "webtransport": "https://203.0.113.7:47801",
            "cert_hashes": ["ab".repeat(32)],
        });
        match room {
            // The room's own join info.
            Some(id) => {
                one["room"] = id.into();
                for (k, v) in top.as_object().unwrap() {
                    one[k] = v.clone();
                }
                one
            }
            None => {
                one["id"] = "tuesday".into();
                one["title"] = "Tuesday ride".into();
                one["state"] = "open".into();
                top["rooms"] = serde_json::json!([one]);
                top
            }
        }
        .to_string()
    }

    fn site() -> Vec<(String, Vec<u8>)> {
        let root = r#"{"signed": {"format": 1, "version": "v1", "created_unix_s": 1, "source": "t",
            "zones": [{"zone": "32N", "easting0": 454000, "northing0": 5414000,
              "name": "Made-up Forest", "origin": [48.877, 8.373],
              "tile_size_m": 1000, "samples": 101, "blocks": ["32N/448/5408/16"]}],
            "manifests": []}}"#;
        vec![
            (
                "https://files.invalid/worlds/grid/latest".into(),
                b"v1".to_vec(),
            ),
            (
                "https://files.invalid/worlds/grid/v1/root.json".into(),
                root.as_bytes().to_vec(),
            ),
        ]
    }

    /// The menu with Where to ride over a server from memory.
    fn app() -> (App, Server) {
        let server = Server::default();
        let s = server.clone();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .init_resource::<ButtonInput<KeyCode>>()
            .add_message::<bevy::input::keyboard::KeyboardInput>()
            .insert_resource(crate::UiPlatform(
                ocw_client::menu::model::Platform::Desktop,
            ))
            .insert_resource(ocw_render::RideView::new(ocw_world::Route::test_loop()))
            .init_resource::<Did>()
            .insert_resource(crate::world_list::memory_source(
                "https://files.invalid/worlds/catalogue.json",
                site(),
                |w, spec, at| {
                    w.resource_mut::<Did>()
                        .opened
                        .push(format!("{spec} {at:?}"));
                    Ok("opened".into())
                },
            ))
            .insert_resource(RoomsSource {
                url: Arc::new(|_| Some(URL.into())),
                fetch: Arc::new(move |url, inbox| {
                    let mut g = s.0.lock().unwrap();
                    g.1.push(url.clone());
                    *inbox.lock().unwrap() =
                        Some(g.0.get(&url).cloned().ok_or("connection refused".into()));
                }),
                join: |w, j| {
                    w.resource_mut::<Did>().joined.push(j.clone());
                    Ok("joining".into())
                },
                joined: |_| None,
                riding: |w, _| w.resource::<Did>().riding.clone(),
                roads_ready: |_, _, _| true,
            })
            .add_plugins((
                crate::settings::SettingsPlugin,
                crate::weather::WeatherPlugin,
                crate::timemachine::TimeMachinePlugin,
                crate::riders_page::RidersPagePlugin,
                crate::world_list::WorldListPlugin,
                crate::menu::MenuPlugin,
            ))
            .insert_resource(crate::menu::MenuHooks {
                rows: |w, p| (p == Page::Worlds).then(|| crate::places::where_rows(w)),
                ..Default::default()
            });
        app.update();
        (app, server)
    }

    fn updates(app: &mut App, n: usize) {
        for _ in 0..n {
            app.update();
        }
    }

    fn open(app: &mut App) {
        app.world_mut()
            .resource_mut::<MenuState>()
            .queue(Action::OpenSub(Page::Worlds));
        updates(app, 4);
        let (lat, lon) = here();
        app.world_mut()
            .resource_mut::<ConsoleState>()
            .queue(format!("world.pick {lat} {lon}"));
        updates(app, 3);
    }

    fn items(app: &App) -> Vec<String> {
        app.world().resource::<MenuView>().items.clone()
    }

    fn focused(app: &App) -> Option<usize> {
        Some(app.world().resource::<MenuView>().focused)
    }

    /// Clicks the row that starts with `label`.
    fn click(app: &mut App, label: &str) {
        let row = items(app)
            .iter()
            .position(|i| i.starts_with(label))
            .unwrap_or_else(|| panic!("{label}: {:?}", items(app)));
        app.world_mut()
            .resource_mut::<MenuState>()
            .queue(Action::Click(row));
        updates(app, 3);
    }

    /// The first answer of the page a row's click asks on.
    fn yes(app: &mut App) {
        app.world_mut()
            .resource_mut::<MenuState>()
            .queue(Action::Click(0));
        updates(app, 4);
    }

    fn said(app: &App) -> String {
        app.world()
            .resource::<ocw_render::RideView>()
            .app_message
            .clone()
            .unwrap_or_default()
    }

    /// Spec 3.2.1 *Riding with others at a place*, from the row to the
    /// app's join: the room first, the ride alone second; the room is asked
    /// for again right before the join.
    #[test]
    fn the_row_joins_the_room_at_the_picked_place() {
        let (mut app, server) = app();
        server.answers(URL, 200, info(None, 3, false));
        server.answers(TUESDAY, 200, info(Some("tuesday"), 3, false));
        open(&mut app);
        let v = items(&app);
        let at = |l: &str| v.iter().position(|i| i.starts_with(l));
        assert!(at(WITH_OTHERS).unwrap() < at(ALONE).unwrap(), "{v:?}");
        // Enter / A rides, never lands on the row that says where.
        assert_eq!(focused(&app), at(WITH_OTHERS), "{v:?}");
        assert!(
            v[at(WITH_OTHERS).unwrap()].contains("Tuesday ride, 3 riders, 1.2 km"),
            "{v:?}"
        );
        click(&mut app, WITH_OTHERS);
        yes(&mut app);
        assert_eq!(server.asked(TUESDAY), 1);
        let did = app.world().resource::<Did>();
        assert_eq!(did.joined.len(), 1);
        let j = &did.joined[0];
        let (lat, lon) = here();
        assert_eq!(j.room, "tuesday");
        let at = j.at.expect("the picked place");
        assert!((at.0 - lat).abs() < 1e-5 && (at.1 - lon).abs() < 1e-5);
        let alone = j.alone.as_ref().expect("the ride alone there");
        assert!(alone.0.ends_with("#32N"), "{alone:?}");
        assert!(did.opened.is_empty(), "no ride alone");
    }

    /// Offline (or without rooms) the page is as ever, and does not wait.
    #[test]
    fn without_an_answer_the_page_is_as_before() {
        let (mut app, server) = app();
        open(&mut app);
        let v = items(&app);
        assert!(server.asked(URL) > 0);
        assert!(v.iter().any(|i| i.starts_with(RIDE_FROM_HERE)), "{v:?}");
        assert!(!v.iter().any(|i| i.starts_with(WITH_OTHERS)), "{v:?}");
        click(&mut app, RIDE_FROM_HERE);
        yes(&mut app);
        assert_eq!(app.world().resource::<Did>().opened.len(), 1);
    }

    /// The room fills up or closes, or the server goes away, between the
    /// list and the join: said, the menu is back at the place with the
    /// reason and the ride alone, and nothing rides by itself.
    #[test]
    fn a_room_gone_at_the_join_brings_the_menu_back() {
        for (answer, why) in [
            (
                Some((200, info(Some("tuesday"), 8, true))),
                "Tuesday ride is full",
            ),
            (
                Some((404, r#"{"room": "tuesday", "state": "unknown"}"#.to_owned())),
                "Tuesday ride is not open any more",
            ),
            (None, "the server did not answer"),
        ] {
            let (mut app, server) = app();
            server.answers(URL, 200, info(None, 3, false));
            open(&mut app);
            match answer {
                Some((status, body)) => server.answers(TUESDAY, status, body),
                None => server.offline(),
            }
            click(&mut app, WITH_OTHERS);
            yes(&mut app);
            updates(&mut app, 4);
            assert!(said(&app).starts_with(why), "{}", said(&app));
            let did = app.world().resource::<Did>();
            assert!(did.joined.is_empty() && did.opened.is_empty());
            assert_eq!(
                app.world().resource::<MenuState>().menu.page(),
                Some(MenuPage::Sub(Page::Worlds)),
                "{why}"
            );
            let v = items(&app);
            let row = v.iter().find(|i| i.starts_with(WITH_OTHERS)).unwrap();
            assert!(row.contains(&why[..20]), "{v:?}");
            let alone = v.iter().position(|i| i.starts_with(ALONE));
            assert_eq!(focused(&app), alone, "{why}: {v:?}");
            click(&mut app, ALONE);
            yes(&mut app);
            assert_eq!(app.world().resource::<Did>().opened.len(), 1, "{why}");
        }
    }

    /// The answer is there before the menu has closed (a slow phone's long
    /// frames): the place is not forgotten with the closing menu, whatever
    /// the order of the frame's systems.
    #[test]
    fn an_answer_before_the_menu_has_closed_keeps_the_place() {
        for late in 0..4 {
            let (mut app, server) = app();
            server.answers(URL, 200, info(None, 3, false));
            server.answers(TUESDAY, 200, info(Some("tuesday"), 8, true));
            open(&mut app);
            let (lat, lon) = here();
            let line = format!("room.join tuesday {lat} {lon}");
            app.world_mut().resource_mut::<ConsoleState>().queue(line);
            updates(&mut app, late);
            app.world_mut()
                .resource_mut::<MenuState>()
                .queue(Action::Close);
            updates(&mut app, 90);
            let v = items(&app);
            assert!(v.iter().any(|i| i.starts_with(ALONE)), "{late}: {v:?}");
        }
    }

    /// The fitting room is the one ridden in: no join, no new page – the
    /// server is asked to move the rider to the place.
    #[test]
    fn the_own_room_only_moves_the_rider() {
        let (mut app, server) = app();
        server.answers(URL, 200, info(None, 3, false));
        // A client welcomed by a server that knows start places.
        let route_net = {
            use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
            ocw_world::RoadNetwork::new(RoadGraph {
                vertices: vec![[-3000.0, 300.0], [3000.0, 300.0]],
                edges: vec![Edge {
                    id: EdgeId(1),
                    from: VertexId(0),
                    to: VertexId(1),
                    points: vec![[-3000.0, 300.0], [3000.0, 300.0]],
                    class: RoadClass::Tertiary,
                    name: Some("Talstrasse".into()),
                    width_m: 6.0,
                    bridge: false,
                    tunnel: false,
                    dead_end_m: None,
                    boundary: false,
                    oneway: Oneway::No,
                    osm_way: 1,
                    bike: ocw_world::graph::BikeAccess::Open,
                    profile: Vec::new(),
                }],
                boundary_vertices: Default::default(),
            })
        };
        let net = Arc::new(route_net);
        let (edge, offset_m, forward) = net.start_near([0.0, 300.0]).unwrap();
        let mut game = ocw_server::GameServer::new(
            ocw_server::Course::FreeRide {
                net: net.clone(),
                start: ocw_sim::FreeRideStart {
                    edge,
                    offset_m,
                    forward,
                },
            },
            ocw_server::ServerConfig {
                geo_projection: Some(Projection::Utm(frame())),
                ..Default::default()
            },
        );
        let mut c = ClientCore::free_ride(net, "Ada Rider", ocw_core::RiderProfile::default())
            .with_projection(Projection::Utm(frame()));
        let conn = game.connect();
        for m in game.handle(conn, &c.hello()) {
            c.on_server_message(&m, 0.0);
        }
        assert!(c.starts_at_place());
        app.insert_resource(TestClient(c))
            .insert_resource(crate::RideAccess {
                client: |w| w.get_resource::<TestClient>().map(|c| &c.0),
                client_mut: |w| {
                    w.get_resource_mut::<TestClient>()
                        .map(|c| c.map_unchanged(|c| &mut c.0))
                },
                send: |w, m| w.resource_mut::<Did>().sent.push(m),
            });
        app.world_mut().resource_mut::<Did>().riding = Some("tuesday".into());
        open(&mut app);
        let v = items(&app);
        assert!(
            v.iter()
                .any(|i| i.starts_with(WITH_OTHERS) && i.contains("your ride")),
            "{v:?}"
        );
        click(&mut app, WITH_OTHERS);
        yes(&mut app);
        assert_eq!(server.asked(TUESDAY), 0);
        let did = app.world().resource::<Did>();
        assert!(did.joined.is_empty() && did.opened.is_empty());
        let (lat, lon) = here();
        let restart = did
            .sent
            .iter()
            .find(|m| {
                matches!(ocw_protocol::decode_client(m), Ok(C::Restart(r))
                    if r.start_at.is_some_and(|p| (p.lat_deg - lat).abs() < 1e-5
                        && (p.lon_deg - lon).abs() < 1e-5))
            })
            .expect("moved")
            .clone();
        // And the server does it.
        for m in game.handle(conn, &restart) {
            let _ = m;
        }
        let _ = game.tick();
        let p = game.session().places()[0];
        assert!((p[0] - 1380.0).abs() < 20.0, "{p:?}");
    }
}
