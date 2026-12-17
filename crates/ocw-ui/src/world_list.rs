//! World → Change world's streamed worlds in both apps (spec 3.2.1 *World
//! menu*): the server's world list ([`ocw_worldstore::world_list`]) fetched
//! in the background when the page opens (and on `world.list-refresh`),
//! kept in [`StreamedWorldsMenu`] for the page's rows
//! ([`ocw_client::menu::streamed`]), and `world.open SPEC` – what a row
//! runs – handed to the app.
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

/// The app's side of the list.
#[derive(Resource, Clone)]
pub struct WorldListSource {
    /// The world catalogue of the server the app uses
    /// (`ocw_worldstore::world_list::list_url_for`).
    pub url: String,
    pub fetch: Arc<FetchFn>,
    /// `world.open SPEC`: ride that world.
    pub open: fn(&mut World, &str) -> Result<String, String>,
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
                    .about("Ride a streamed world of the server's list: its URL (a grid zone's root.json#ZONE or a package's manifest.json)")
                    .arg(Arg::new("spec").required(true)),
                |world, m| {
                    let spec = m.get_one::<String>("spec").cloned().unwrap_or_default();
                    let open = world
                        .get_resource::<WorldListSource>()
                        .map(|s| s.open)
                        .ok_or("this app has no streamed worlds")?;
                    open(world, spec.trim().trim_matches('"'))
                },
            ));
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

/// The Change world page asks for the list when it opens and none is
/// there (a failed fetch waits for the retry row).
fn start_on_page(world: &mut World) {
    let shown = world
        .get_resource::<MenuState>()
        .and_then(|m| m.menu.page())
        == Some(MenuPage::Sub(Page::Worlds));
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
            ListState::Loaded(list.worlds)
        }
        Err(e) => {
            warn!("world list: {e}");
            ListState::Failed(e)
        }
    };
}

/// A source for tests: the list from memory, answered at once.
pub fn memory_source(
    url: &str,
    files: Vec<(String, Vec<u8>)>,
    open: fn(&mut World, &str) -> Result<String, String>,
) -> WorldListSource {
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
pub fn offline_source(
    url: &str,
    open: fn(&mut World, &str) -> Result<String, String>,
) -> WorldListSource {
    WorldListSource {
        url: url.into(),
        fetch: Arc::new(|url, inbox| {
            *inbox.lock().expect("not poisoned") = Some(Err(format!("{url}: connection refused")));
        }),
        open,
    }
}
