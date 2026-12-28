//! World → Change world's streamed worlds in both apps (spec 3.2.1 *World
//! menu*): the server's world list ([`ocw_worldstore::world_list`]) fetched
//! in the background when the page opens, every [`REFRESH_S`] seconds
//! while it is open (and on `world.list-refresh`) – a region the server
//! publishes appears on an open globe –, kept in [`StreamedWorldsMenu`]
//! for the page's rows ([`ocw_client::menu::streamed`]), and `world.open
//! SPEC [--start X,Z | --at LAT,LON]` – what a row and *Ride from here*
//! run – handed to the app; why it cannot start is said on the screen
//! ([`say`]). The globe beside the page picks start points
//! ([`crate::start_pick`]).
//!
//! The app supplies [`WorldListSource`]: the list's URL, how to fetch it
//! (the desktop on a thread over its pinned-host HTTPS, the browser with
//! `fetch()`, tests from memory) and how to open a world (the desktop's
//! ride switch, the browser's page of that world), and the list kept on
//! this device ([`KeptList`]). The menu never waits on the network: the
//! page shows the last list, then the server's; when the server does not
//! answer, a row says how old the shown list is.

use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::menu::model::Page as MenuPage;
use ocw_client::menu::streamed::{ListState, OPEN_COMMAND, REFRESH_COMMAND, StreamedWorlds};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_worldstore::world_list::{ListedWorld, StartAt, WorldList};

use crate::menu::MenuState;

/// While a page with the list is open it is asked for again this often
/// (s): four small files with their ETags, 304 when nothing changed.
pub const REFRESH_S: f64 = 60.0;
/// Opening the page asks again when the last ask is older than this (s).
const REOPEN_S: f64 = 10.0;
/// How long [`say`]'s message shows (s).
const SAID_S: f64 = 12.0;

/// Where a fetch puts its answer.
pub type Inbox = Arc<Mutex<Option<Result<WorldList, String>>>>;

/// Starts a fetch of the list at the URL; the answer goes to the inbox.
pub type FetchFn = dyn Fn(String, Inbox) + Send + Sync;

/// `world.open SPEC [--start X,Z | --at LAT,LON]` in an app: ride that
/// world (a free ride from the road nearest the start, else the app's).
pub type OpenFn = fn(&mut World, &str, Option<StartAt>) -> Result<String, String>;

/// The last list kept on this device.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeptList {
    pub worlds: Vec<ListedWorld>,
    pub fetched_unix_s: i64,
}

/// The app's side of the list.
#[derive(Resource, Clone)]
pub struct WorldListSource {
    /// The world catalogue of the server the app uses
    /// (`ocw_worldstore::world_list::list_url_for`).
    pub url: String,
    pub fetch: Arc<FetchFn>,
    /// `world.open SPEC [--start X,Z | --at LAT,LON]`: ride that world.
    pub open: OpenFn,
    /// The list kept from an earlier run (shown until the server's comes,
    /// and offline).
    pub kept: Option<KeptList>,
}

/// What World → Change world shows of the server's list.
#[derive(Resource, Default, Debug, Clone)]
pub struct StreamedWorldsMenu(pub StreamedWorlds);

/// The fetch in flight, when the last one began and when the last list
/// came.
#[derive(Resource, Default)]
struct Pending {
    inbox: Option<Inbox>,
    asked_s: Option<f64>,
    fetched_unix_s: Option<i64>,
    /// The kept list was put in place.
    kept_taken: bool,
}

/// When [`say`]'s message goes into the view: after the app's own.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct SaidSet;

/// What the app said last about a ride that could not start.
#[derive(Resource, Default)]
struct Said(Option<(String, f64)>);

/// Says `msg` on the screen for a while (the HUD's app message, both
/// apps): a ride asked for from the menu that does not start is never
/// silent.
pub fn say(world: &mut World, msg: impl Into<String>) {
    let until = crate::now(world) + SAID_S;
    world.get_resource_or_insert_with(Said::default).0 = Some((msg.into(), until));
}

/// The server refused the world this app asked it for
/// (`Notice::WorldRefused`): on the screen, the menu has closed. The
/// server's list of the worlds it knows is for the console, not here.
pub fn say_refused(world: &mut World, why: &str) {
    let why = why.split(" (known: ").next().unwrap_or(why);
    say(world, format!("The ride was not changed: {why}"));
}

/// [`say`]'s message in the view, as long as it lasts.
fn show_said(world: &mut World) {
    let Some((msg, until)) = world.resource::<Said>().0.clone() else {
        return;
    };
    let over = crate::now(world) >= until;
    if over {
        world.resource_mut::<Said>().0 = None;
    }
    if let Some(mut v) = world.get_resource_mut::<ocw_render::RideView>() {
        if over {
            if v.app_message.as_deref() == Some(&msg) {
                v.app_message = None;
            }
        } else if v.app_message.as_deref() != Some(&msg) {
            v.app_message = Some(msg);
        }
    }
}

pub struct WorldListPlugin;

impl Plugin for WorldListPlugin {
    fn build(&self, app: &mut App) {
        crate::start_pick::build(app);
        crate::globe_names::build(app);
        crate::globe_roads::build(app);
        crate::places::build(app);
        crate::where_to_ride::build(app);
        crate::wall_globe::build(app);
        crate::rooms::build(app);
        crate::planned::build(app);
        crate::ride_line::build(app);
        app.init_resource::<StreamedWorldsMenu>()
            .init_resource::<Pending>()
            .init_resource::<Said>()
            .add_systems(Update, (start_on_page, pump).chain())
            .add_systems(Update, show_said.in_set(SaidSet).after(crate::RideViewSet))
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new(REFRESH_COMMAND)
                    .about("World -> Change world: fetch the server's list of streamed worlds again"),
                |world, _| refresh(world),
            ))
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new("world.list")
                    .about("The server's streamed worlds (World -> Change world), as last fetched"),
                |world, _| Ok(list_text(world)),
            ))
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new(OPEN_COMMAND)
                    .about("Ride a streamed world of the server's list: its URL (the earth's …/earth/root.json#LAT,LON or a package's manifest.json); --start X,Z or --at LAT,LON: a free ride from the road nearest that point (its metres, or degrees)")
                    .arg(Arg::new("spec").required(true))
                    .arg(
                        Arg::new("start")
                            .long("start")
                            .allow_hyphen_values(true)
                            .help("X,Z in the world's local metres"),
                    )
                    .arg(
                        Arg::new("at")
                            .long("at")
                            .allow_hyphen_values(true)
                            .conflicts_with("start")
                            .help("LAT,LON in degrees"),
                    ),
                |world, m| {
                    let spec = m.get_one::<String>("spec").cloned().unwrap_or_default();
                    let start = match (m.get_one::<String>("start"), m.get_one::<String>("at")) {
                        (Some(v), _) => Some(StartAt::Local(parse_start(v)?)),
                        (None, Some(v)) => {
                            let (lat, lon) = ocw_worldstore::stream::grid::parse_lat_lon(v)
                                .ok_or_else(|| format!("--at {v}: LAT,LON in degrees"))?;
                            Some(StartAt::LatLon(lat, lon))
                        }
                        (None, None) => None,
                    };
                    let open = world
                        .get_resource::<WorldListSource>()
                        .map(|s| s.open)
                        .ok_or("this app has no streamed worlds")?;
                    let done = open(world, spec.trim().trim_matches('"'), start);
                    if let Err(e) = &done {
                        warn!(%spec, "world.open: {e}");
                        say(world, format!("This ride did not start: {e}"));
                    }
                    done
                },
            ));
    }
}

/// `X,Z` (finite metres within 10 000 km).
pub fn parse_start(v: &str) -> Result<[f64; 2], String> {
    let (x, z) = v
        .split_once(',')
        .ok_or_else(|| format!("--start {v}: X,Z"))?;
    let p = [
        x.trim()
            .parse::<f64>()
            .map_err(|_| format!("--start {v}: X,Z"))?,
        z.trim()
            .parse::<f64>()
            .map_err(|_| format!("--start {v}: X,Z"))?,
    ];
    if p.iter().all(|c| c.is_finite() && c.abs() < 1e7) {
        Ok(p)
    } else {
        Err(format!("--start {v}: out of range"))
    }
}

/// Starts a fetch (a running one is left alone). What is listed stays
/// listed until the answer comes.
pub fn refresh(world: &mut World) -> Result<String, String> {
    let source = world
        .get_resource::<WorldListSource>()
        .cloned()
        .ok_or("this app has no world list")?;
    let host = ocw_client::public::host_of(&source.url).to_owned();
    let now = crate::now(world);
    take_kept(world, &source);
    {
        let mut menu = world.resource_mut::<StreamedWorldsMenu>();
        menu.0.host = host.clone();
        if !matches!(menu.0.state, ListState::Loaded(_)) {
            menu.0.state = ListState::Loading;
        }
    }
    let mut pending = world.resource_mut::<Pending>();
    pending.asked_s = Some(now);
    if pending.inbox.is_some() {
        return Ok(format!("already fetching the world list of {host}"));
    }
    let inbox: Inbox = Arc::new(Mutex::new(None));
    pending.inbox = Some(inbox.clone());
    debug!(url = %source.url, "fetching the world list");
    (source.fetch)(source.url.clone(), inbox);
    Ok(format!("fetching the world list of {host} ..."))
}

/// The list kept on this device is the last list until one is fetched.
fn take_kept(world: &mut World, source: &WorldListSource) {
    if std::mem::replace(&mut world.resource_mut::<Pending>().kept_taken, true) {
        return;
    }
    let Some(kept) = source.kept.clone().filter(|k| !k.worlds.is_empty()) else {
        return;
    };
    world.resource_mut::<Pending>().fetched_unix_s =
        (kept.fetched_unix_s > 0).then_some(kept.fetched_unix_s);
    let mut menu = world.resource_mut::<StreamedWorldsMenu>();
    if menu.0.last.is_empty() {
        menu.0.last = kept.worlds;
        menu.0.revision += 1;
    }
}

/// "21 Dec 2026, 14:05 UTC".
pub fn when_label(unix_s: i64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (days, s) = (unix_s.div_euclid(86_400), unix_s.rem_euclid(86_400));
    // Civil from days (proleptic Gregorian, March-based years).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{day} {} {year}, {:02}:{:02} UTC",
        MONTHS[(month - 1) as usize],
        s / 3600,
        s % 3600 / 60
    )
}

fn unix_now() -> i64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The list as text (`world.list`).
fn list_text(world: &World) -> String {
    let Some(m) = world.get_resource::<StreamedWorldsMenu>() else {
        return "no world list".into();
    };
    let s = &m.0;
    if let Some(at) = &s.stale {
        return format!(
            "{} did not answer; the last list ({at}): {}",
            s.host,
            s.last
                .iter()
                .map(|w| w.title.clone())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    match &s.state {
        ListState::Idle => "the world list is not fetched yet (world.list-refresh)".into(),
        ListState::Loading => format!("fetching the world list of {} ...", s.host),
        ListState::Failed(e) => format!("the world list of {} did not answer: {e}", s.host),
        ListState::Loaded(list) if list.is_empty() => {
            format!("{} lists no streamed worlds", s.host)
        }
        ListState::Loaded(list) => list
            .iter()
            .map(|w| {
                format!(
                    "{}: {} ({})",
                    w.title,
                    ocw_client::menu::streamed::value(s, w),
                    w.spec
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// The pages that show what the server has – Where to ride and its place
/// pages (spec 4.7.5 E6), and every page with the globe – ask for the
/// list when they open and every [`REFRESH_S`] while they are open. The start
/// room asks once: its globe has a pin at each map, and *Where to ride*
/// opens with them - not with `net.public_server` off, which stops what the
/// app asks for by itself (spec 3.2.8); the page itself still asks.
fn start_on_page(world: &mut World, mut was_shown: Local<bool>) {
    let shown = matches!(
        world.get_resource::<MenuState>().and_then(|m| m.menu.page()),
        Some(MenuPage::Sub(p)) if p.is_place_page() || crate::regions::with_globe(p)
    );
    let opened = !std::mem::replace(&mut *was_shown, shown) && shown;
    if !world.contains_resource::<WorldListSource>() {
        return;
    }
    let now = crate::now(world);
    let age = world.resource::<Pending>().asked_s.map(|t| now - t);
    if !shown {
        let server = world
            .get_resource::<crate::rooms::RoomsSource>()
            .is_none_or(|s| (s.url)(world).is_some());
        if age.is_none() && server && crate::room::list_open(world) {
            let _ = refresh(world);
        }
        return;
    }
    let due = match age {
        None => true,
        Some(a) => a >= if opened { REOPEN_S } else { REFRESH_S },
    };
    if due || world.resource::<StreamedWorldsMenu>().0.state == ListState::Idle {
        let _ = refresh(world);
    }
}

/// The fetch's answer; a pick made before is located again when what is
/// listed changed.
fn pump(world: &mut World) {
    let Some(got) = world
        .resource::<Pending>()
        .inbox
        .as_ref()
        .and_then(|i| i.lock().ok()?.take())
    else {
        return;
    };
    world.resource_mut::<Pending>().inbox = None;
    let mut changed = false;
    match got {
        Ok(list) => {
            world.resource_mut::<Pending>().fetched_unix_s = Some(unix_now());
            let menu = &mut world.resource_mut::<StreamedWorldsMenu>().0;
            changed = menu.last != list.worlds;
            if changed || !matches!(menu.state, ListState::Loaded(_)) {
                info!(
                    worlds = list.worlds.len(),
                    titles = %list.worlds.iter().map(ListedWorld::key).collect::<Vec<_>>().join(", "),
                    "world list fetched"
                );
                for n in &list.notes {
                    warn!("world list: left out: {n}");
                }
            }
            if changed {
                menu.revision += 1;
                // Kept for the globe while a later fetch fails (offline).
                menu.last.clone_from(&list.worlds);
            }
            menu.stale = None;
            menu.state = ListState::Loaded(list.worlds);
        }
        Err(e) => {
            warn!("world list: {e}");
            let at = world.resource::<Pending>().fetched_unix_s;
            let menu = &mut world.resource_mut::<StreamedWorldsMenu>().0;
            menu.stale = (!menu.last.is_empty())
                .then(|| at.map_or_else(|| "an earlier one".into(), when_label));
            menu.state = ListState::Failed(e);
        }
    }
    let pick = world
        .resource::<StreamedWorldsMenu>()
        .0
        .pick
        .as_ref()
        .filter(|_| changed)
        .map(|p| (p.lat, p.lon));
    if let Some((lat, lon)) = pick {
        crate::start_pick::pick_at(world, lat, lon);
    }
}

/// A source for tests: the list from memory, answered at once.
pub fn memory_source(url: &str, files: Vec<(String, Vec<u8>)>, open: OpenFn) -> WorldListSource {
    use ocw_worldstore::world_list::{Answer, ListFetch};
    let files = Arc::new(files);
    WorldListSource {
        url: url.into(),
        fetch: Arc::new(move |url, inbox| {
            let files = files.clone();
            let got = ListFetch::new(&url).run(|u| {
                files
                    .iter()
                    .find(|(k, _)| k == u)
                    .map_or(Answer::Missing, |(_, b)| Answer::Body(b.clone()))
            });
            *inbox.lock().expect("not poisoned") = Some(got);
        }),
        open,
        kept: None,
    }
}

/// A source whose site does not answer (tests of the offline row).
pub fn offline_source(url: &str, open: OpenFn) -> WorldListSource {
    WorldListSource {
        url: url.into(),
        fetch: Arc::new(|url, inbox| {
            *inbox.lock().expect("not poisoned") = Some(Err(format!("{url}: connection refused")));
        }),
        open,
        kept: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::globe::GlobeMarks;
    use ocw_client::menu::model::Action;
    use ocw_client::menu::pages::Page;
    use ocw_client::menu::streamed::{STALE, status_rows};
    use ocw_worldstore::made_up_site::{Region, Site};
    use ocw_worldstore::world_list::ListedArea;
    use std::time::Duration;

    const URL: &str = "https://files.invalid/worlds/catalogue.json";

    fn opened(_: &mut World, _: &str, _: Option<StartAt>) -> Result<String, String> {
        Err("not in this test".into())
    }

    /// The made-up regions, one block each, side by side.
    const REGIONS: [(&str, &str); 2] = [("Alpha", "32N/400/5408/8"), ("Beta", "32N/408/5408/8")];

    /// The site whose earth has the regions `names`.
    fn site(names: &[&str]) -> Vec<(String, Vec<u8>)> {
        let of = |n: &&str| {
            let (name, block) = REGIONS.iter().find(|r| r.0 == *n).expect("a region");
            Region::new(name, &[block])
        };
        if names.is_empty() {
            return Vec::new();
        }
        Site::earth(&names.iter().map(of).collect::<Vec<_>>()).files
    }

    fn app(step_s: u64) -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ocw_render::console::ConsoleCorePlugin))
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                Duration::from_secs(step_s),
            ))
            .init_resource::<MenuState>()
            .insert_resource(ocw_render::RideView::new(ocw_world::Route::test_loop()))
            .add_plugins(WorldListPlugin);
        // Steps longer than the 0.25 s a frame may take by default.
        app.world_mut()
            .resource_mut::<Time<Virtual>>()
            .set_max_delta(Duration::from_secs(step_s.max(1)));
        app
    }

    fn page(app: &mut App, p: Page) {
        let mut m = app.world_mut().resource_mut::<MenuState>();
        m.menu.apply(Action::Open);
        m.menu.apply(Action::OpenSub(p));
    }

    /// The regions on the globe, by the land the list covers.
    fn regions(app: &App) -> Vec<&'static str> {
        let m = &app.world().resource::<StreamedWorldsMenu>().0;
        let covers = |block: &str| {
            let sq: Vec<i32> = (block.split('/').skip(1))
                .map(|v| v.parse().unwrap())
                .collect();
            m.globe_worlds().iter().any(|w| match &w.area {
                Some(ListedArea::Blocks { blocks, .. }) => blocks.iter().any(|b| b[..] == sq[..]),
                _ => false,
            })
        };
        (REGIONS.iter().filter(|r| covers(r.1)))
            .map(|r| r.0)
            .collect()
    }

    /// A region published while Where to ride is open appears on its globe
    /// without an app update and without leaving the page; the list never
    /// falls back to "loading" meanwhile, and with the page closed nothing
    /// is asked for.
    #[test]
    fn a_region_published_while_the_page_is_open_appears() {
        let mut app = app(5);
        app.insert_resource(memory_source(URL, site(&["Alpha"]), opened));
        page(&mut app, Page::Worlds);
        app.world_mut()
            .resource_mut::<crate::globe::GlobeView>()
            .shown = true;
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(regions(&app), ["Alpha"]);
        app.insert_resource(memory_source(URL, site(&["Alpha", "Beta"]), opened));
        app.update();
        assert_eq!(regions(&app), ["Alpha"], "not asked again at once");
        for _ in 0..(REFRESH_S as usize / 5 + 2) {
            app.update();
            let s = &app.world().resource::<StreamedWorldsMenu>().0.state;
            assert!(matches!(s, ListState::Loaded(_)), "{s:?}");
        }
        assert_eq!(regions(&app), ["Alpha", "Beta"]);
        // The globe draws them.
        let v = app.world().resource::<crate::globe::GlobeView>();
        if v.shown && v.purpose == crate::globe::GlobePurpose::StartPoint {
            assert!(!app.world().resource::<GlobeMarks>().areas.is_empty());
        }
        // Closed: no more asking.
        app.world_mut()
            .resource_mut::<MenuState>()
            .menu
            .apply(Action::Close);
        app.insert_resource(memory_source(URL, site(&[]), opened));
        for _ in 0..30 {
            app.update();
        }
        assert_eq!(regions(&app), ["Alpha", "Beta"]);
    }

    /// Every time the page opens the list is asked for at once, not only the
    /// first time: what was published meanwhile is there.
    #[test]
    fn the_page_opened_again_asks_at_once() {
        let mut app = app(1);
        app.insert_resource(memory_source(URL, site(&["Alpha"]), opened));
        let to = |app: &mut App, open: bool| {
            if open {
                page(app, Page::Worlds);
            } else {
                let mut m = app.world_mut().resource_mut::<MenuState>();
                m.menu.apply(Action::Close);
            }
            for _ in 0..if open { 2 } else { REOPEN_S as usize + 2 } {
                app.update();
            }
        };
        to(&mut app, true);
        assert_eq!(regions(&app), ["Alpha"]);
        for (sites, want) in [
            (vec!["Alpha", "Beta"], vec!["Alpha", "Beta"]),
            (vec!["Beta"], vec!["Beta"]),
        ] {
            to(&mut app, false);
            app.insert_resource(memory_source(URL, site(&sites), opened));
            to(&mut app, true);
            assert_eq!(regions(&app), want);
        }
    }

    /// Offline the list kept on this device is shown, marked with its
    /// date; the server's list takes the mark away.
    #[test]
    fn offline_shows_the_kept_list_marked() {
        let mut app = app(1);
        let kept = {
            let mut get = site(&["Alpha"]);
            ocw_worldstore::world_list::ListFetch::new(URL)
                .run(|u| match get.iter_mut().find(|(k, _)| k == u) {
                    Some((_, b)) => ocw_worldstore::world_list::Answer::Body(b.clone()),
                    None => ocw_worldstore::world_list::Answer::Missing,
                })
                .unwrap()
        };
        let mut source = offline_source(URL, opened);
        source.kept = Some(KeptList {
            worlds: kept.worlds,
            fetched_unix_s: 1_798_035_900,
        });
        app.insert_resource(source);
        page(&mut app, Page::Worlds);
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(regions(&app), ["Alpha"]);
        let rows = status_rows(&app.world().resource::<StreamedWorldsMenu>().0);
        assert_eq!(rows[0].label, STALE);
        assert_eq!(
            rows[0].value.as_deref(),
            Some("last list: 23 Dec 2026, 14:25 UTC")
        );
        app.insert_resource(memory_source(URL, site(&["Alpha"]), opened));
        refresh(app.world_mut()).unwrap();
        app.update();
        assert!(status_rows(&app.world().resource::<StreamedWorldsMenu>().0).is_empty());
    }

    /// `world.open` that is refused says why in the ride's view, for a
    /// while, and leaves another message alone.
    #[test]
    fn a_refused_ride_is_said_on_the_screen() {
        let mut app = app(1);
        app.insert_resource(memory_source(URL, Vec::new(), opened));
        app.world_mut()
            .resource_mut::<ocw_render::console::ConsoleState>()
            .queue("world.open x --at 42.5,1.5");
        app.update();
        app.update();
        let msg = |app: &App| {
            app.world()
                .resource::<ocw_render::RideView>()
                .app_message
                .clone()
        };
        assert_eq!(
            msg(&app).as_deref(),
            Some("This ride did not start: not in this test")
        );
        for _ in 0..20 {
            app.update();
        }
        assert_eq!(msg(&app), None);
    }
}
