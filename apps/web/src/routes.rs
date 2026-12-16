//! The route library in the browser app (spec 2.7 *The route library*,
//! Q1 (a)): Navi → Routes lists the page's world package's routes and the
//! library's routes of that world (the shared list,
//! `ocw_client::menu::routes`). A library route is fetched when it is
//! chosen with the page's `fetch()`, checked by its size and SHA-256
//! against the signed `routes.json`, and kept in the page's storage (the
//! Origin Private File System, folder [`STORE_DIR`]); the page then starts
//! again with `?route=<library id>`, which matches the kept GPX file onto
//! the package's roads (`crate::world::world_ride`). The index is kept
//! too, so a kept route rides offline.
//!
//! Where the library is: `?routes=URL` (`off`: none), else the page
//! configuration's `routes`, else the files site's
//! (`ocw_worldstore::route_library::DEFAULT_ROUTES_URL`) – on a
//! development page (localhost) `routes/routes.json` beside the page, so
//! the tests never reach the network.
//!
//! The jobs (open the library, fetch a chosen route) run in the browser
//! as `spawn_local` tasks over `fetch()` and OPFS; natively (the tests)
//! over [`NativeRouteSite`]'s in-memory fetch and store.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::menu::routes::{LIBRARY_COMMAND, LibraryEntry};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_world::manifest::TrustStore;
use ocw_worldstore::route_library::{LibraryRoute, RouteIndex, for_world, page};
use ocw_worldstore::stream::{ChunkStore, RangeFetch};

/// The page's OPFS folder of the route library (the index and the kept
/// GPX files).
pub const STORE_DIR: &str = "ocw-routes";
/// The library on a development page: beside the page.
pub const DEV_ROUTES: &str = "routes/routes.json";
/// The console command that rides a package route in the browser (the
/// page starts again with `?route=`).
pub const ROUTE_COMMAND: &str = "ride.route";

/// A library route's GPX file, ready for the ride's start.
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryRide {
    pub route: LibraryRoute,
    pub gpx: Vec<u8>,
}

/// The library route the page's `?route=` names, for the ride's start.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum StartRoute {
    /// `?route=` names no library route.
    #[default]
    None,
    /// Being fetched (or read from the page's storage).
    Waiting(String),
    Ready(LibraryRide),
    Failed(String),
}

/// A job for the library's task.
#[derive(Debug, Clone, PartialEq)]
pub enum Job {
    /// Read the kept index, fetch a fresh one, and the start route.
    Open { start: Option<String> },
    /// Fetch, check and keep a chosen route.
    Fetch { id: String },
}

/// What the page knows of the route library.
#[derive(Debug, Default)]
pub struct LibraryState {
    /// The verified index (fetched, or the kept one offline).
    pub index: Option<RouteIndex>,
    /// The routes kept in the page's storage (`id@version`).
    pub kept: BTreeSet<String>,
    /// The last download's error (a note in the list).
    pub error: Option<String>,
    /// A route being fetched.
    pub busy: Option<String>,
    pub start: StartRoute,
    /// A chosen route is kept: the page starts again on it.
    pub chosen: Option<String>,
    pub jobs: Vec<Job>,
    /// The index was looked for (fetched or not).
    pub opened: bool,
}

/// `id@version`.
pub fn kept_key(r: &LibraryRoute) -> String {
    format!("{}@{}", r.id, r.version)
}

/// Whether `?route=` names a library route (ids have a `/`, package
/// route names in page links never do: `liechtenstein/vaduz-malbun`).
pub fn is_library_id(route: &str) -> bool {
    route.contains('/')
}

/// The page's route library.
#[derive(Resource, Clone)]
pub struct WebRouteLibrary {
    /// Where `routes.json` is.
    pub url: String,
    /// The page's trust (the worlds'): the index must be signed by it.
    pub trust: TrustStore,
    pub state: Arc<Mutex<LibraryState>>,
}

impl WebRouteLibrary {
    /// The library at `url`, opened at once; `start`: the page's `?route=`
    /// when it names a library route.
    pub fn new(url: impl Into<String>, trust: TrustStore, route: Option<&str>) -> Self {
        let start = route.filter(|r| is_library_id(r)).map(str::to_owned);
        let state = LibraryState {
            start: start.clone().map_or(StartRoute::None, StartRoute::Waiting),
            jobs: vec![Job::Open { start }],
            ..LibraryState::default()
        };
        Self {
            url: url.into(),
            trust,
            state: Arc::new(Mutex::new(state)),
        }
    }

    /// The library's routes of the world `world_id` the list shows beside
    /// the package's routes `package_names` (`for_world`: none with the
    /// name of a package route).
    pub fn entries(&self, world_id: &str, package_names: &[&str]) -> Vec<LibraryEntry> {
        let s = self.state.lock().expect("not poisoned");
        let Some(index) = &s.index else {
            return Vec::new();
        };
        for_world(index, world_id, package_names)
            .into_iter()
            .map(|r| LibraryEntry {
                id: r.id.clone(),
                name: r.name.clone(),
                length_m: r.length_m,
                climb_m: r.climb_m,
                kept: s.kept.contains(&kept_key(r)),
            })
            .collect()
    }

    pub fn error(&self) -> Option<String> {
        self.state.lock().expect("not poisoned").error.clone()
    }

    /// The start route, once it is no longer being fetched.
    pub fn start(&self) -> StartRoute {
        self.state.lock().expect("not poisoned").start.clone()
    }
}

/// The library's URL for the page: `?routes=` (`off`: none), the page
/// configuration's, the files site's; a development page's beside it.
pub fn library_url(query: Option<&str>, page: Option<&str>, dev_page: bool) -> Option<String> {
    let pick = |v: &str| (!v.trim().is_empty() && v.trim() != "off").then(|| v.trim().to_owned());
    match (query, page) {
        (Some(q), _) => pick(q),
        (None, Some(p)) => pick(p),
        (None, None) if dev_page => Some(DEV_ROUTES.into()),
        (None, None) => Some(ocw_worldstore::route_library::DEFAULT_ROUTES_URL.into()),
    }
}

fn now_unix_s() -> i64 {
    ocw_server::unix_now_ms() / 1000
}

/// Opens the library: the index (fetched, else the kept one), which of
/// its routes are kept, and the start route.
async fn open<F: RangeFetch, S: ChunkStore>(
    fetch: Option<&F>,
    store: &S,
    lib: &WebRouteLibrary,
    start: Option<String>,
) {
    let index = page::index(fetch, store, &lib.url, &lib.trust, now_unix_s()).await;
    let mut kept = BTreeSet::new();
    if let Ok(index) = &index {
        for r in &index.routes {
            if page::kept_route(store, r).await.is_some() {
                kept.insert(kept_key(r));
            }
        }
    }
    let start_route = match (&start, &index) {
        (None, _) => StartRoute::None,
        (Some(id), Err(e)) => StartRoute::Failed(format!(
            "library route {id}: the route library could not be read ({e})"
        )),
        (Some(id), Ok(index)) => match index.route(id) {
            None => StartRoute::Failed(format!("the route library has no route {id:?}")),
            Some(r) => match page::route(fetch, store, &lib.url, r).await {
                Ok(gpx) => {
                    kept.insert(kept_key(r));
                    StartRoute::Ready(LibraryRide {
                        route: r.clone(),
                        gpx,
                    })
                }
                Err(e) => StartRoute::Failed(e),
            },
        },
    };
    if let Err(e) = &index {
        warn!("route library: {e}");
    }
    let mut s = lib.state.lock().expect("not poisoned");
    s.index = index.ok();
    s.kept.extend(kept);
    s.start = start_route;
    s.opened = true;
}

/// Fetches, checks and keeps a chosen route; the page then starts again
/// on it ([`LibraryState::chosen`]).
async fn fetch_route<F: RangeFetch, S: ChunkStore>(
    fetch: Option<&F>,
    store: &S,
    lib: &WebRouteLibrary,
    id: String,
) {
    let route = lib
        .state
        .lock()
        .expect("not poisoned")
        .index
        .as_ref()
        .and_then(|i| i.route(&id).cloned());
    let got = match &route {
        None => Err(format!("no library route {id:?}")),
        Some(r) => page::route(fetch, store, &lib.url, r).await.map(|_| ()),
    };
    let mut s = lib.state.lock().expect("not poisoned");
    s.busy = None;
    match got {
        Ok(()) => {
            if let Some(r) = &route {
                s.kept.insert(kept_key(r));
            }
            s.error = None;
            s.chosen = Some(id);
        }
        Err(e) => {
            warn!("library route: {e}");
            s.error = Some(e);
        }
    }
}

/// The tests' library site: an in-memory fetch (`None`: offline) and the
/// page's storage.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Resource, Default)]
pub struct NativeRouteSite {
    pub fetch: Option<ocw_worldstore::stream::MemoryFetch>,
    pub store: Arc<ocw_worldstore::stream::MemoryStore>,
}

/// The page the library opened (`?route=…`): the browser goes there;
/// natively the tests read it.
#[derive(Resource, Default, Debug)]
pub struct OpenedRoute(pub Option<String>);

/// Runs the library's jobs.
fn run_jobs(world: &mut World) {
    let Some(lib) = world.get_resource::<WebRouteLibrary>().cloned() else {
        return;
    };
    let jobs = std::mem::take(&mut lib.state.lock().expect("not poisoned").jobs);
    if jobs.is_empty() {
        return;
    }
    #[cfg(target_arch = "wasm32")]
    for job in jobs {
        let lib = lib.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let store = crate::browser::OpfsStore::open_dir(STORE_DIR).await;
            let fetch = Some(&crate::browser::BrowserFetch);
            match &store {
                Ok(store) => run(fetch, store, &lib, job).await,
                Err(e) => {
                    // No OPFS: nothing is kept (fetched for this page only).
                    warn!("route library: {e}; routes are not kept");
                    let mem = ocw_worldstore::stream::MemoryStore::default();
                    run(fetch, &mem, &lib, job).await;
                }
            }
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let Some(site) = world.get_resource::<NativeRouteSite>() else {
            let mut s = lib.state.lock().expect("not poisoned");
            s.opened = true;
            s.busy = None;
            if let StartRoute::Waiting(id) = &s.start {
                s.start = StartRoute::Failed(format!("library route {id}: no route library here"));
            }
            return;
        };
        for job in jobs {
            bevy::tasks::block_on(run(site.fetch.as_ref(), &site.store, &lib, job));
        }
    }
}

async fn run<F: RangeFetch, S: ChunkStore>(
    fetch: Option<&F>,
    store: &S,
    lib: &WebRouteLibrary,
    job: Job,
) {
    match job {
        Job::Open { start } => open(fetch, store, lib, start).await,
        Job::Fetch { id } => fetch_route(fetch, store, lib, id).await,
    }
}

/// A chosen route is kept: the page starts again on it.
fn follow_chosen(world: &mut World) {
    let Some(lib) = world.get_resource::<WebRouteLibrary>() else {
        return;
    };
    let Some(id) = lib.state.lock().expect("not poisoned").chosen.take() else {
        return;
    };
    if let Err(e) = open_route(world, &id) {
        warn!("library route: {e}");
    }
}

/// Starts the page again on `route` (a package route's slug or a library
/// id).
pub(crate) fn open_route(world: &mut World, route: &str) -> Result<(), String> {
    let query = crate::route_query(&crate::ui::page_query(), route);
    info!(query = %query, "another route: the page starts again on it");
    world.resource_mut::<OpenedRoute>().0 = Some(route.to_owned());
    crate::ui::open_page(&query)
}

/// Refuses a route change in a shared ride (the host chooses it).
pub(crate) fn alone(world: &World) -> Result<(), String> {
    if world
        .get_resource::<crate::plugin::Session>()
        .is_some_and(|s| s.0.is_remote())
    {
        return Err(
            "in a shared ride the host chooses the route (leave the shared ride to ride another)"
                .into(),
        );
    }
    Ok(())
}

/// `ride.library-route ID`: rides the library route ID – at once when it
/// is kept, else after fetching and checking it.
pub fn choose(world: &mut World, id: &str) -> Result<String, String> {
    alone(world)?;
    let lib = world
        .get_resource::<WebRouteLibrary>()
        .cloned()
        .ok_or("no route library on this page (?routes=off)")?;
    let world_id = world
        .get_resource::<crate::world::WorldStream>()
        .and_then(|s| s.world_id.clone())
        .ok_or("no world on this page: library routes are ridden on its roads")?;
    let mut s = lib.state.lock().expect("not poisoned");
    let route = s
        .index
        .as_ref()
        .ok_or("the route library is not here (yet): open the menu online")?
        .route(id)
        .cloned()
        .ok_or_else(|| format!("no library route {id:?}"))?;
    if !ocw_world::grid::same_world(&route.world, &world_id) {
        return Err(format!(
            "{} is a route of {}, not of this page's world ({world_id})",
            route.name, route.world
        ));
    }
    if s.kept.contains(&kept_key(&route)) {
        s.chosen = Some(route.id.clone());
        return Ok(format!(
            "riding {}: the page starts again on it",
            route.name
        ));
    }
    if s.busy.is_some() {
        return Err("a library route is being downloaded; try again when it is done".into());
    }
    s.busy = Some(route.id.clone());
    s.error = None;
    s.jobs.push(Job::Fetch {
        id: route.id.clone(),
    });
    Ok(format!("downloading {} ({})", route.name, route.id))
}

/// `ride.route NAME`: rides a route of the page's world package.
pub fn ride_package_route(world: &mut World, name: &str) -> Result<String, String> {
    alone(world)?;
    let found = world
        .get_resource::<crate::world::WorldStream>()
        .and_then(|s| {
            s.routes
                .iter()
                .find(|r| {
                    r.name.eq_ignore_ascii_case(name)
                        || crate::world::slug(&r.name) == crate::world::slug(name)
                })
                .map(|r| r.name.clone())
        })
        .ok_or_else(|| format!("no route {name:?} in this page's world"))?;
    open_route(world, &crate::world::slug(&found))?;
    Ok(format!("riding {found}: the page starts again on it"))
}

pub struct WebRoutesPlugin;

impl Plugin for WebRoutesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<OpenedRoute>()
            .add_systems(PreUpdate, run_jobs.before(crate::world::stream_world))
            .add_systems(Update, follow_chosen);
        app.console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(LIBRARY_COMMAND)
                .about("Ride a route of the route library (Navi -> Routes): fetched and checked first if this page does not keep it yet")
                .arg(Arg::new("id").required(true)),
            |world, m| {
                let id = m.get_one::<String>("id").expect("required").clone();
                choose(world, &id)
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(ROUTE_COMMAND)
                .about("Ride a route of the page's world package (Navi -> Routes): the page starts again on it")
                .arg(Arg::new("name").required(true)),
            |world, m| {
                let name = m.get_one::<String>("name").expect("required").clone();
                ride_package_route(world, &name)
            },
        ));
    }
}
