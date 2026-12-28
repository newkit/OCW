//! The start room's *Where to ride* (spec 3.2.8 stage 6): what the pages of
//! [`ocw_client::menu::where_to_ride`] show and do. The globe beside them is
//! *Change world*'s ([`crate::globe`], [`crate::start_pick`]); a route is
//! read with the globe's own block fetcher ([`crate::globe_roads`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use clap::{Arg, Command};
use ocw_client::globe::{GlobeCamera, Viewport};
use ocw_client::host::HostHere;
use ocw_client::menu::model::{Action, Menu, Page as MenuPage};
use ocw_client::menu::open_rooms::RowLook;
use ocw_client::menu::pages::{Page, Row};
use ocw_client::menu::places::{self, Place};
use ocw_client::menu::streamed::{ListState, lat_lon_label};
use ocw_client::menu::where_to_ride::{
    CARD_COMMAND, Chosen, HereAsk, OwnRoute, RIDE_COMMAND, ROUTE_COMMAND, RouteHere, Source,
    WITH_COMMAND, WhereInfo, With as Company, is_page, row_place,
};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_render::menu::{CompanionRow, ListRow, MenuCompanion, MenuView};

use crate::globe::{GlobeMarks, GlobeView};
use crate::globe_names::GlobeNames;
use crate::globe_roads::{GlobeBlockFetch, RouteAsk, RouteInbox};
use crate::menu::MenuState;
use crate::world_list::StreamedWorldsMenu;

/// Where the rider's GPX files come to.
pub type OwnInbox = Arc<Mutex<Option<Vec<OwnRoute>>>>;

/// Where the answers about this device come to: [`HereAsk::key`] and whether
/// a ride opens without the network.
pub type HereInbox = Arc<Mutex<Vec<(String, bool)>>>;

/// What an app with files of its own gives the pages.
#[derive(Resource, Clone)]
pub struct WhereSource {
    /// Reads the rider's GPX files into the inbox, off the main thread.
    pub own: fn(&World, OwnInbox),
    /// Looks for the files of rides on this device, off the main thread;
    /// every one asked for is answered.
    pub here: fn(&World, Vec<HereAsk>, HereInbox),
    /// The app can serve a ride (`host.here`).
    pub can_host: bool,
}

/// The focus rests this long on a place before the globe flies there (s):
/// not to every row the mouse passes.
const REST_S: f64 = 0.35;
/// The country shown round a place (km).
const ROUND_KM: f64 = 15.0;
/// *Ride* that comes by itself under the focus does nothing for this long
/// (s), as *Join* ([`crate::rooms`]).
const RIDE_QUIET_S: f64 = 0.6;
/// A point this near a named place has its name (km).
const AT_PLACE_KM: f64 = 0.5;

/// What was looked for on this device.
#[derive(Default)]
struct Here {
    asked: Vec<String>,
    known: Arc<HashMap<String, bool>>,
    inbox: HereInbox,
}

/// The pages' state.
#[derive(Resource, Default)]
pub struct WhereState {
    pub chosen: Option<Chosen>,
    own: Vec<Arc<OwnRoute>>,
    own_inbox: Option<OwnInbox>,
    /// What the pages show, made at the head of the frame.
    now: Arc<WhereInfo>,
    here: Here,
    /// The places near the last start, with what they were made from.
    near: Option<(NearKey, Vec<(Place, f64)>)>,
    /// The route on its way to the globe, or there ([`RouteHere::key`]).
    route: Option<(String, Option<RouteInbox>)>,
    /// When a route whose line did not come is asked for again.
    again_s: Option<f64>,
    /// The page of the last frame.
    page: Option<Page>,
    /// The focused place, since when, and whether the globe went there.
    rest: Option<(Place, f64, bool)>,
    /// The card's place in the last frame and whether *Ride* rode there; and
    /// until when it is quiet.
    rode: Option<((f64, f64), bool)>,
    quiet_s: Option<f64>,
}

/// A route's line that did not come is asked for again after this (s).
const AGAIN_S: f64 = 5.0;

type NearKey = ((f64, f64), u64);

pub(crate) fn build(app: &mut App) {
    app.init_resource::<WhereState>()
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(CARD_COMMAND)
                .about("The start room's Where to ride: the card of the place NAME at LAT LON")
                .arg(Arg::new("name").required(true))
                .arg(Arg::new("lat").required(true).allow_negative_numbers(true))
                .arg(Arg::new("lon").required(true).allow_negative_numbers(true)),
            |world, m| {
                let num = |k: &str| -> Result<f64, String> {
                    m.get_one::<String>(k)
                        .and_then(|v| v.parse::<f64>().ok())
                        .filter(|v| v.is_finite())
                        .ok_or_else(|| format!("{k}: not a number"))
                };
                let (lat, lon) = (num("lat")?, num("lon")?);
                if lat.abs() > 90.0 || lon.abs() > 180.0 {
                    return Err(format!("{CARD_COMMAND}: LAT LON in degrees"));
                }
                let name = m.get_one::<String>("name").cloned().unwrap_or_default();
                let known = listed(world, &name, lat, lon);
                choose(world, known);
                Ok(name)
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(ROUTE_COMMAND)
                .about(
                    "The route of the start room's place card: a key of its page, a name, or none",
                )
                .arg(Arg::new("route").required(true).num_args(1..)),
            |world, m| {
                let words: Vec<String> = m
                    .get_many::<String>("route")
                    .map(|v| v.cloned().collect())
                    .unwrap_or_default();
                set_route(world, &words.join(" "))
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(WITH_COMMAND)
                .about("With whom the start room's place card rides")
                .arg(
                    Arg::new("who")
                        .required(true)
                        .value_parser(["next", "prev", "alone", "others", "host"]),
                ),
            |world, m| {
                let info = info(world);
                let want = match m.get_one::<String>("who").map(String::as_str) {
                    Some("prev") => info.step_with(-1),
                    Some("next") => info.step_with(1),
                    Some("others") => Company::Others,
                    Some("host") => Company::Host,
                    _ => Company::Alone,
                };
                if !info.withs().contains(&want) {
                    return Err("not here now".into());
                }
                let c = info.choose_with(want).ok_or("no place chosen")?;
                world.resource_mut::<WhereState>().chosen = Some(c);
                Ok(format!("{want:?}").to_lowercase())
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(RIDE_COMMAND).about("Ride what the start room's place card says"),
            |world, _| {
                ride(world).inspect_err(|e| {
                    if crate::room::in_room(world) {
                        crate::room::failed(world, e.clone());
                    }
                })
            },
        ));
}

/// The place as the pages list it (what it is), else as it was given.
fn listed(world: &World, name: &str, lat: f64, lon: f64) -> Place {
    let i = &world.resource::<WhereState>().now;
    let at = |p: &&Place| places::distance_km((p.lat, p.lon), (lat, lon)) < 0.01;
    let all = i.places.results.iter().chain(&i.places.recent);
    let near = i.near.iter().map(|(p, _)| p);
    let known = all.chain(near).find(at).cloned();
    let known = known.or_else(|| places::featured().into_iter().find(|p| at(&p)));
    match known {
        Some(p) => Place {
            detail: if p.detail == "recent" {
                "one of your last places".into()
            } else {
                p.detail
            },
            ..p
        },
        None => Place::new(name, "", lat, lon),
    }
}

/// The card is of `place` now, with nothing chosen on it.
fn choose(world: &mut World, place: Place) {
    let (lat, lon) = (place.lat, place.lon);
    crate::start_pick::pick_at(world, lat, lon);
    world.resource_mut::<WhereState>().chosen = Some(Chosen::new(place));
    show(world, &round(lat, lon));
}

/// A point of the globe was pressed: its card.
pub(crate) fn pressed(world: &mut World, lat: f64, lon: f64) {
    let files = name_files(world);
    let place = match places::place_at(&files, lat, lon) {
        Some((p, km)) if km <= AT_PLACE_KM => Place::new(&p.name, &p.detail, lat, lon),
        Some((p, _)) => Place::new(
            &format!("Near {}", p.name),
            "a point on the globe",
            lat,
            lon,
        ),
        None => Place::new(&lat_lon_label(lat, lon), "a point on the globe", lat, lon),
    };
    crate::start_pick::pick_at(world, lat, lon);
    // (The camera stays: the rider sees the point pressed.)
    world.resource_mut::<WhereState>().chosen = Some(Chosen::new(place));
    let mut menu = world.resource_mut::<MenuState>();
    match menu.menu.page() {
        Some(MenuPage::Sub(Page::PlaceCard)) => {}
        Some(MenuPage::Sub(Page::PlaceRoutes)) => menu.queue(Action::Back),
        _ => menu.queue(Action::OpenSub(Page::PlaceCard)),
    }
    // The list has the keys again: its first row rides.
    if let Some(mut v) = world.get_resource_mut::<GlobeView>() {
        v.keys = false;
    }
}

fn name_files(world: &World) -> Vec<Arc<ocw_world::grid::names::NameIndex>> {
    let worlds = world.get_resource::<StreamedWorldsMenu>();
    let names = world.get_resource::<GlobeNames>();
    match (worlds, names) {
        (Some(w), Some(n)) => n.store.place_files(w.0.globe_worlds()),
        _ => Vec::new(),
    }
}

fn set_route(world: &mut World, which: &str) -> Result<String, String> {
    let route = if which == "none" {
        None
    } else {
        let all = info(world).routes();
        let found = all
            .iter()
            .find(|r| r.key() == which)
            .or_else(|| all.iter().find(|r| r.name.eq_ignore_ascii_case(which)));
        Some(found.ok_or("no such route near this place")?.clone())
    };
    let mut s = world.resource_mut::<WhereState>();
    let c = s.chosen.as_mut().ok_or("no place chosen")?;
    // The rooms open at a place are free rides.
    if route.is_some() && c.with == Company::Others {
        c.with = Company::Alone;
        c.room = None;
    }
    let said = route.as_ref().map_or("none".into(), RouteHere::shown);
    c.route = route;
    Ok(said)
}

/// `place.ride`.
fn ride(world: &mut World) -> Result<String, String> {
    let info = info(world);
    info.ride_now()?;
    let c = info.chosen.clone().ok_or("no place chosen")?;
    let Some(r) = &c.route else {
        let room = match c.with {
            Company::Others => Some(info.room().ok_or("the room has closed")?.id),
            _ => None,
        };
        return crate::places::go_in(world, &c.place, room.as_deref());
    };
    let line = route_line(&info, r).ok_or("no map where it starts")?;
    crate::places::remember(world, &c.place);
    info!(route = %r.shown(), %line, "ride a route from the start room");
    world.resource_mut::<ConsoleState>().queue(line);
    Ok(r.shown())
}

/// The console line that rides route `r`.
fn route_line(info: &WhereInfo, r: &RouteHere) -> Option<String> {
    let spec = info.route_spec(r)?;
    Some(match &r.from {
        Source::Map { .. } => format!("ride.switch --world \"{spec}\" --route \"{}\"", r.name),
        Source::File { path, .. } => {
            format!("ride.switch --world \"{spec}\" --route-gpx \"{path}\"")
        }
    })
}

/// The ride *Ride* of the open card would start alone, as its console line
/// (spec 3.2.8 stage 10: it is prepared meanwhile). `None`: no card is
/// open, it cannot be ridden, or it is a ride with others.
pub fn next_ride(world: &World) -> Option<String> {
    if open_page(world) != Some(Page::PlaceCard) {
        return None;
    }
    let info = info(world);
    info.ride_now().ok()?;
    let c = info.chosen.as_ref().filter(|c| c.with == Company::Alone)?;
    match &c.route {
        Some(r) => route_line(&info, r),
        None => {
            let p = info.pick.as_ref()?;
            let same = (p.lat, p.lon) == (c.place.lat, c.place.lon);
            same.then(|| p.ride_line())?
        }
    }
}

/// What the pages show, made anew.
fn info(world: &World) -> WhereInfo {
    let menu = world.get_resource::<StreamedWorldsMenu>();
    let s = world.resource::<WhereState>();
    let (pick, offline) = menu.map_or((None, false), |m| {
        let offline = match m.0.state {
            ListState::Loaded(_) => false,
            ListState::Failed(_) => true,
            // Asked again: as it was.
            _ => s.now.offline,
        };
        (m.0.pick.clone(), offline)
    });
    WhereInfo {
        places: crate::places::info(world),
        chosen: s.chosen.clone(),
        pick,
        own: s.own.clone(),
        offline,
        here: s.here.known.clone(),
        can_host: world
            .get_resource::<WhereSource>()
            .is_some_and(|w| w.can_host),
        near: s.near.as_ref().map(|n| n.1.clone()).unwrap_or_default(),
    }
}

/// The room's page of these that is open.
fn open_page(world: &World) -> Option<Page> {
    let menu = &world.get_resource::<MenuState>()?.menu;
    match menu.page() {
        Some(MenuPage::Sub(p)) if crate::room::in_room(world) && is_page(p) => Some(p),
        _ => None,
    }
}

/// The head and the end of the menu's frame: the pages know what is there
/// now.
pub(crate) fn prepare(world: &mut World) {
    if !world.contains_resource::<WhereState>() {
        return;
    }
    let page = open_page(world);
    let was = std::mem::replace(&mut world.resource_mut::<WhereState>().page, page);
    if page.is_none() {
        let in_room = crate::room::in_room(world);
        // The question about the trainer, or a page of the hosted ride, lies
        // over the card: its route stays for the way back. Never in a ride,
        // whichever page it began from, nor on another page with the globe.
        let on_top = in_room && world.get_resource::<MenuState>().is_some_and(|m| {
            let globe =
                matches!(m.menu.page(), Some(MenuPage::Sub(p)) if crate::regions::with_globe(p));
            m.menu.on_a_page() && !globe
        });
        if !on_top {
            let mut s = world.resource_mut::<WhereState>();
            s.rest = None;
            s.rode = None;
            clear_route(world);
        }
        if !in_room {
            forget_here(world);
        }
        return;
    }
    follow_near(world);
    follow_here(world);
    if page == Some(Page::PlaceCard) && was != page {
        ask_own(world);
    }
    take_own(world);
    let new = Arc::new(info(world));
    // *Ride* of the open card that can be pressed only now.
    let rides = new
        .chosen
        .as_ref()
        .filter(|_| page == Some(Page::PlaceCard))
        .map(|c| ((c.place.lat, c.place.lon), new.ride_now().is_ok()));
    let now = crate::now(world);
    let mut s = world.resource_mut::<WhereState>();
    let same = s.rode.zip(rides).filter(|(a, b)| a.0 == b.0);
    match same {
        Some(((_, false), (_, true))) => s.quiet_s = Some(now + RIDE_QUIET_S),
        Some(_) => {}
        None => s.quiet_s = None,
    }
    s.rode = rides;
    s.now = new;
    follow_focus(world);
    follow_route(world);
}

/// Whether *Ride* has only just come to the open card.
pub(crate) fn ride_just_came(world: &World) -> bool {
    open_page(world) == Some(Page::PlaceCard)
        && world
            .get_resource::<WhereState>()
            .and_then(|s| s.quiet_s)
            .is_some_and(|t| crate::now(world) < t)
}

/// What of the pages' places can be ridden without the network: asked while
/// the map server is silent, forgotten when it answers and after a ride
/// (which keeps more).
fn follow_here(world: &mut World) {
    let info = info(world);
    if !info.offline {
        forget_here(world);
        return;
    }
    let source = world.get_resource::<WhereSource>().map(|w| w.here);
    let mut s = world.resource_mut::<WhereState>();
    let got: Vec<(String, bool)> = s
        .here
        .inbox
        .lock()
        .map(|mut g| std::mem::take(&mut *g))
        .unwrap_or_default();
    if !got.is_empty() {
        Arc::make_mut(&mut s.here.known).extend(got);
    }
    // One look at a time.
    if s.here.asked.iter().any(|k| !s.here.known.contains_key(k)) {
        return;
    }
    let new: Vec<HereAsk> = info
        .asks()
        .into_iter()
        .filter(|a| !s.here.known.contains_key(&a.key))
        .collect();
    if new.is_empty() {
        return;
    }
    s.here.asked = new.iter().map(|a| a.key.clone()).collect();
    let inbox = s.here.inbox.clone();
    match source {
        Some(look) => look(world, new, inbox),
        // An app that keeps no files.
        None => {
            if let Ok(mut g) = inbox.lock() {
                g.extend(new.into_iter().map(|a| (a.key, false)));
            }
        }
    }
}

fn forget_here(world: &mut World) {
    let mut s = world.resource_mut::<WhereState>();
    if !s.here.asked.is_empty() {
        // (An answer still under way goes to the old inbox.)
        s.here = Here::default();
    }
}

/// The places near the last start.
fn follow_near(world: &mut World) {
    let last = crate::places::recent(world).first().map(|p| (p.lat, p.lon));
    let Some(last) = last else {
        world.resource_mut::<WhereState>().near = None;
        return;
    };
    let rev = world
        .get_resource::<GlobeNames>()
        .map_or(0, |n| n.store.revision());
    let key = (last, rev);
    if world
        .resource::<WhereState>()
        .near
        .as_ref()
        .is_some_and(|n| n.0 == key)
    {
        return;
    }
    let near = places::near(&name_files(world), last.0, last.1);
    world.resource_mut::<WhereState>().near = Some((key, near));
}

fn ask_own(world: &mut World) {
    let Some(source) = world.get_resource::<WhereSource>().cloned() else {
        return;
    };
    if world.resource::<WhereState>().own_inbox.is_some() {
        return;
    }
    let inbox = OwnInbox::default();
    world.resource_mut::<WhereState>().own_inbox = Some(inbox.clone());
    (source.own)(world, inbox);
}

fn take_own(world: &mut World) {
    let mut s = world.resource_mut::<WhereState>();
    let got = s
        .own_inbox
        .as_ref()
        .and_then(|i| i.lock().ok().and_then(|mut g| g.take()));
    if let Some(got) = got {
        s.own_inbox = None;
        s.own = got.into_iter().map(Arc::new).collect();
    }
}

/// The globe goes to the place under the focus.
fn follow_focus(world: &mut World) {
    let now = crate::now(world);
    let menu = &world.resource::<MenuState>().menu;
    let on_list = matches!(
        menu.page(),
        Some(MenuPage::Sub(Page::Worlds | Page::PlacesMore))
    );
    let place = focused_row(menu).filter(|_| on_list).and_then(row_place);
    let mut s = world.resource_mut::<WhereState>();
    let Some(place) = place else {
        s.rest = None;
        return;
    };
    match &mut s.rest {
        Some((p, since, went)) if *p == place => {
            if *went || now - *since < REST_S {
                return;
            }
            *went = true;
        }
        _ => {
            s.rest = Some((place, now, false));
            return;
        }
    }
    let (lat, lon) = (place.lat, place.lon);
    crate::start_pick::pick_at(world, lat, lon);
    show(world, &round(lat, lon));
}

/// The chosen route on the globe while its card or the routes are open: a
/// file's points are known, the map's are read. The start point is the
/// route's then, and the place's again without it.
fn follow_route(world: &mut World) {
    let s = world.resource::<WhereState>();
    let of_card = matches!(s.page, Some(Page::PlaceCard | Page::PlaceRoutes));
    let chosen = s.chosen.as_ref().filter(|_| of_card);
    let place = chosen.map(|c| (c.place.lat, c.place.lon));
    let route = chosen.and_then(|c| c.route.clone());
    let key = route.as_ref().map(RouteHere::key);
    if key.as_ref() != s.route.as_ref().map(|r| &r.0) {
        clear_route(world);
        let Some((r, key)) = route.zip(key) else {
            // Without a route the card is of its place again. (On the list
            // the place with the focus is.)
            if let Some((lat, lon)) = place {
                crate::start_pick::pick_at(world, lat, lon);
            }
            return;
        };
        crate::start_pick::pick_at(world, r.start.0, r.start.1);
        match r.from {
            Source::File { points, .. } => {
                world.resource_mut::<WhereState>().route = Some((key, None));
                draw_route(world, points.to_vec());
            }
            Source::Map { spec, block } => {
                show(world, &round(r.start.0, r.start.1));
                ask_line(world, key, spec, r.name, block);
            }
        }
        return;
    }
    let t = crate::now(world);
    let mut s = world.resource_mut::<WhereState>();
    if s.again_s.is_some_and(|at| t >= at)
        && let Some((r, key)) = route.zip(key)
        && let Source::Map { spec, block } = r.from
    {
        ask_line(world, key, spec, r.name, block);
        return;
    }
    let Some((_, inbox)) = &mut s.route else {
        return;
    };
    let got = inbox
        .as_ref()
        .and_then(|i| i.lock().ok().and_then(|mut g| g.take()));
    match got {
        Some(Ok(line)) => {
            *inbox = None;
            info!(
                blocks = line.blocks.len(),
                "the chosen route is on the globe"
            );
            draw_route(world, line.points);
        }
        // It can still be ridden: the load says what is wrong. The network
        // may be back a moment later.
        Some(Err(e)) => {
            *inbox = None;
            s.again_s = Some(t + AGAIN_S);
            warn!("the chosen route is not drawn: {e}");
        }
        None => {}
    }
}

/// Asks for the line of a route of the map.
fn ask_line(world: &mut World, key: String, spec: String, name: String, block: String) {
    let inbox = RouteInbox::default();
    let mut s = world.resource_mut::<WhereState>();
    s.route = Some((key, Some(inbox.clone())));
    s.again_s = None;
    if let Some(f) = world.get_resource::<GlobeBlockFetch>() {
        f.0.route(RouteAsk { spec, name, block }, inbox);
    }
}

fn draw_route(world: &mut World, points: Vec<[f64; 3]>) {
    let at: Vec<(f64, f64)> = points.iter().map(|p| (p[0], p[1])).collect();
    if let Some(mut m) = world.get_resource_mut::<GlobeMarks>() {
        m.route = points;
        m.revision += 1;
    }
    show(world, &at);
}

fn clear_route(world: &mut World) {
    let mut s = world.resource_mut::<WhereState>();
    (s.route, s.again_s) = (None, None);
    if let Some(mut m) = world.get_resource_mut::<GlobeMarks>()
        && !m.route.is_empty()
    {
        m.route.clear();
        m.revision += 1;
    }
}

/// The corners of the country round a place.
fn round(lat: f64, lon: f64) -> Vec<(f64, f64)> {
    let d = ROUND_KM / 111.0;
    let e = d / lat.to_radians().cos().max(0.1);
    [(d, 0.0), (-d, 0.0), (0.0, e), (0.0, -e)]
        .map(|(a, b)| (lat + a, lon + b))
        .to_vec()
}

/// The globe flies to frame `points`.
fn show(world: &mut World, points: &[(f64, f64)]) {
    let mut q = world.query_filtered::<&Window, With<PrimaryWindow>>();
    let (w, h) = q
        .iter(world)
        .next()
        .map_or((1280.0, 720.0), |w| (w.width(), w.height()));
    let Some(mut v) = world.get_resource_mut::<GlobeView>() else {
        return;
    };
    let r = v.rect.unwrap_or([0.0, 0.0, w * 0.5, h]);
    let vp = Viewport::new(f64::from(r[2]), f64::from(r[3]));
    if let Some(to) = GlobeCamera::frame(vp, points) {
        v.globe.fly_to(to);
    }
}

/// The rows of the room's pages; `None`: not in the room, or another page.
pub(crate) fn rows(world: &World, page: Page) -> Option<Vec<Row>> {
    if !crate::room::in_room(world) || !is_page(page) {
        return None;
    }
    let s = world.get_resource::<WhereState>()?;
    Some(s.now.rows(page))
}

/// What the pages show now.
pub fn now(world: &World) -> Arc<WhereInfo> {
    world.resource::<WhereState>().now.clone()
}

/// The card's ride as a hosted one (`host.here`).
pub fn host_here(world: &World) -> Result<HostHere, String> {
    let i = info(world);
    i.ride_now()?;
    let c = i.chosen.as_ref().ok_or("no place chosen")?;
    let spec = match &c.route {
        Some(r) => i.route_spec(r),
        None => i.start_spec(),
    };
    Ok(HostHere {
        label: c.place.name.clone(),
        spec: spec.ok_or("no map here yet")?,
        at: (c.place.lat, c.place.lon),
        route: c.route.as_ref().map(|r| r.name.clone()),
    })
}

fn focused_row(menu: &Menu) -> Option<&Row> {
    let i = menu.shown_rows().get(menu.focus()).copied().flatten()?;
    menu.all_rows().get(i)
}

fn list_row(l: RowLook) -> ListRow {
    ListRow {
        icon: l.icon,
        second: l.second,
        mark: l.mark,
        grey: l.grey,
    }
}

fn drawn(info: &WhereInfo, menu: &Menu) -> Vec<ListRow> {
    menu.shown_rows()
        .into_iter()
        .map(|r| {
            let row = r.and_then(|i| menu.all_rows().get(i));
            row.map(|r| list_row(info.look(r))).unwrap_or_default()
        })
        .collect()
}

/// The pages in the menu's view: the narrow panel, and in a wide window the
/// card of the focused place beside the list, or beside a card what it is
/// from.
pub(crate) fn dress(world: &World, menu: &Menu, view: &mut MenuView) {
    let Some(MenuPage::Sub(page)) = menu.page() else {
        return;
    };
    if !crate::room::in_room(world) || !is_page(page) {
        return;
    }
    let info = now(world);
    view.dock_right = false;
    view.list = Some(drawn(&info, menu));
    let globe = crate::regions::globe_shown(world);
    if !globe && view.hint.contains("globe") {
        view.hint = "Enter/A select   Esc/B back".into();
    }
    if globe {
        let keys = world.resource::<GlobeView>().keys;
        view.hint = if keys {
            "+/- zoom  Enter/A here  Tab/Y list"
        } else {
            "Tab/Y globe   Esc/B back"
        }
        .into();
    }
    let rows_of = |p: Page| info.rows(p);
    match page {
        Page::Worlds | Page::PlacesMore => {
            if page == Page::Worlds {
                view.status = info.status(globe);
            }
            let row = focused_row(menu);
            let place = row.and_then(row_place);
            view.companion = Some(match place {
                Some(p) => {
                    let of = WhereInfo {
                        chosen: Some(Chosen::new(listed(world, &p.name, p.lat, p.lon))),
                        ..(*info).clone()
                    };
                    MenuCompanion {
                        left: false,
                        title: of.card_title(),
                        text: of.card(),
                        rows: of
                            .rows(Page::PlaceCard)
                            .iter()
                            .map(|r| CompanionRow {
                                label: r.label.clone(),
                                row: list_row(of.look(r)),
                                current: false,
                            })
                            .collect(),
                        click: Some(menu.focus()),
                        ..default()
                    }
                }
                None => {
                    let (title, text) = info.about(row);
                    MenuCompanion {
                        title,
                        text,
                        ..default()
                    }
                }
            });
        }
        Page::PlaceCard | Page::PlaceRoutes => {
            if page == Page::PlaceCard {
                view.title = info.card_title();
                view.text = info.card();
            } else {
                view.status = info.routes_status();
            }
            let Some(under) = menu.under(&rows_of) else {
                return;
            };
            let Some(MenuPage::Sub(below)) = under
                .page()
                .filter(|p| matches!(p, MenuPage::Sub(p) if is_page(*p)))
            else {
                return;
            };
            let looks = drawn(&info, &under);
            let card = below == Page::PlaceCard;
            view.companion = Some(MenuCompanion {
                left: true,
                title: if card {
                    info.card_title()
                } else {
                    below.title().into()
                },
                status: String::new(),
                text: if card {
                    info.with_route_of(focused_row(menu)).card()
                } else {
                    Vec::new()
                },
                rows: under
                    .labels()
                    .into_iter()
                    .zip(looks)
                    .enumerate()
                    .map(|(i, (label, row))| CompanionRow {
                        label,
                        row,
                        current: i == under.focus(),
                    })
                    .collect(),
                click: None,
            });
        }
        _ => {}
    }
}
