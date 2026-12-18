//! World → Change world's streamed worlds in both apps (spec 3.2.1 *World
//! menu*): the server's world list ([`ocw_worldstore::world_list`]) fetched
//! in the background when the page opens (and on `world.list-refresh`),
//! kept in [`StreamedWorldsMenu`] for the page's rows
//! ([`ocw_client::menu::streamed`]), and `world.open SPEC [--start X,Z]`
//! – what a row and *Ride from here* run – handed to the app. The globe
//! beside the page picks start points ([`crate::start_pick`]).
//!
//! The app supplies [`WorldListSource`]: the list's URL, how to fetch it
//! (the desktop on a thread over its pinned-host HTTPS, the browser with
//! `fetch()`, tests from memory) and how to open a world (the desktop's
//! ride switch, the browser's page of that world). The menu never waits
//! on the network: the page shows "loading" and then the list or the
//! retry row.

use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::menu::model::Page as MenuPage;
use ocw_client::menu::pages::Page;
use ocw_client::menu::streamed::{ListState, OPEN_COMMAND, REFRESH_COMMAND, StreamedWorlds};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_worldstore::world_list::WorldList;

use crate::menu::MenuState;

/// Where a fetch puts its answer.
pub type Inbox = Arc<Mutex<Option<Result<WorldList, String>>>>;

/// Starts a fetch of the list at the URL; the answer goes to the inbox.
pub type FetchFn = dyn Fn(String, Inbox) + Send + Sync;

/// `world.open SPEC [--start X,Z]` in an app: ride that world (a free
/// ride from the road nearest X,Z of its metres, else the app's start).
pub type OpenFn = fn(&mut World, &str, Option<[f64; 2]>) -> Result<String, String>;

/// The app's side of the list.
#[derive(Resource, Clone)]
pub struct WorldListSource {
    /// The world catalogue of the server the app uses
    /// (`ocw_worldstore::world_list::list_url_for`).
    pub url: String,
    pub fetch: Arc<FetchFn>,
    /// `world.open SPEC [--start X,Z]`: ride that world.
    pub open: OpenFn,
}

/// What World → Change world shows of the server's list.
#[derive(Resource, Default, Debug, Clone)]
pub struct StreamedWorldsMenu(pub StreamedWorlds);

/// The fetch in flight.
#[derive(Resource, Default)]
struct Pending(Option<Inbox>);

pub struct WorldListPlugin;

impl Plugin for WorldListPlugin {
    fn build(&self, app: &mut App) {
        crate::start_pick::build(app);
        crate::globe_names::build(app);
        crate::globe_roads::build(app);
        crate::places::build(app);
        app.init_resource::<StreamedWorldsMenu>()
            .init_resource::<Pending>()
            .add_systems(Update, (start_on_page, pump).chain())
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
                    .about("Ride a streamed world of the server's list: its URL (a grid zone's root.json#ZONE or a package's manifest.json); --start X,Z: a free ride from the road nearest that point of its metres")
                    .arg(Arg::new("spec").required(true))
                    .arg(
                        Arg::new("start")
                            .long("start")
                            .allow_hyphen_values(true)
                            .help("X,Z in the world's local metres"),
                    ),
                |world, m| {
                    let spec = m.get_one::<String>("spec").cloned().unwrap_or_default();
                    let start = match m.get_one::<String>("start") {
                        Some(v) => Some(parse_start(v)?),
                        None => None,
                    };
                    let open = world
                        .get_resource::<WorldListSource>()
                        .map(|s| s.open)
                        .ok_or("this app has no streamed worlds")?;
                    open(world, spec.trim().trim_matches('"'), start)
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

/// Starts a fetch (a running one is left alone).
pub fn refresh(world: &mut World) -> Result<String, String> {
    let source = world
        .get_resource::<WorldListSource>()
        .cloned()
        .ok_or("this app has no world list")?;
    let host = ocw_client::public::host_of(&source.url).to_owned();
    {
        let mut menu = world.resource_mut::<StreamedWorldsMenu>();
        menu.0.host = host.clone();
        menu.0.state = ListState::Loading;
    }
    if world.resource::<Pending>().0.is_some() {
        return Ok(format!("already fetching the world list of {host}"));
    }
    let inbox: Inbox = Arc::new(Mutex::new(None));
    world.resource_mut::<Pending>().0 = Some(inbox.clone());
    info!(url = %source.url, "fetching the world list");
    (source.fetch)(source.url.clone(), inbox);
    Ok(format!("fetching the world list of {host} ..."))
}

/// The list as text (`world.list`).
fn list_text(world: &World) -> String {
    let Some(m) = world.get_resource::<StreamedWorldsMenu>() else {
        return "no world list".into();
    };
    let s = &m.0;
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

/// Where to ride and its place pages (spec 4.7.5 E6) ask for the list
/// when they open and none is there (a failed fetch waits for the retry
/// row): a featured or recent place is located in it.
fn start_on_page(world: &mut World) {
    let shown = matches!(
        world.get_resource::<MenuState>().and_then(|m| m.menu.page()),
        Some(MenuPage::Sub(p)) if p == Page::Worlds || p.is_place_page()
    );
    if !shown || !world.contains_resource::<WorldListSource>() {
        return;
    }
    if world.resource::<StreamedWorldsMenu>().0.state == ListState::Idle {
        let _ = refresh(world);
    }
}

/// The fetch's answer.
fn pump(mut pending: ResMut<Pending>, mut menu: ResMut<StreamedWorldsMenu>) {
    let Some(inbox) = &pending.0 else { return };
    let Some(got) = inbox.lock().ok().and_then(|mut g| g.take()) else {
        return;
    };
    pending.0 = None;
    menu.0.state = match got {
        Ok(list) => {
            info!(worlds = list.worlds.len(), "world list fetched");
            // Kept for the globe while a later fetch fails (offline).
            menu.0.last.clone_from(&list.worlds);
            ListState::Loaded(list.worlds)
        }
        Err(e) => {
            warn!("world list: {e}");
            ListState::Failed(e)
        }
    };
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
    }
}
