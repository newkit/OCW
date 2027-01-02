//! Switching the ride in the running app (spec §3.2.1, M3): `ride.switch`
//! loads another course (test route, route file, world package in free
//! ride or on one of its routes) on a background thread while the old ride
//! goes on, with a loading notice in the HUD. When it is loaded, the
//! session is rebuilt in one frame:
//!
//! 1. the ride so far is saved as a FIT file (as on exit),
//! 2. the ride options in [`Args`] and the world resources (`WorldInfo`,
//!    `PackageWorld`, `FreeRideSetup`) are replaced, the `RideView` gets
//!    the new route,
//! 3. a new session starts ([`connection::start_session`]): the old local
//!    server's link is dropped (its thread ends), a new server and a new
//!    `ClientCore` join (the rider profile chosen now),
//! 4. the recorder starts a new ride and the render world is rebuilt
//!    ([`ocw_render::rebuild_scene`]).
//!
//! Devices (BLE trainer, sensors, gamepads), the trainer mode, a running
//! video, the camera, HUD, menu and console stay. `ride.import-gpx` matches
//! a GPX file onto the loaded package's roads and saves it as a route of the
//! user. [`catalog`] and [`pages`] are the Ride / Navi lists, [`world`]
//! the World menu (spec §3.2.1: change world, about, conditions).
//!
//! **Shared rides** (`--server`): the server owns the session (§6.1), so
//! a switch to another world is a request to it (only the host may, the
//! server checks); when the server has switched, every client gets a
//! world change, loads the same package here and joins again on the same
//! connection ([`follow_world_change`]). Test routes and the user's own
//! route files are not offered to a shared ride.

pub mod again;
pub(crate) mod ahead;
pub mod catalog;
pub mod choice;
pub mod gpx_host;
pub mod host;
pub mod join;
pub mod library;
pub mod pages;
pub mod progress;
pub mod public;
pub mod retired;
pub mod room;
pub mod setup;
pub mod streamed;
mod tiles;
pub mod world;

use ocw_render::hud::Units;
use ocw_worldstore::world_list::StartAt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError};

use bevy::prelude::*;
use clap::{Arg, ArgAction, Command, value_parser};
use ocw_render::RideView;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};

use crate::Args;
use crate::connection::{self, ClientState, FreeRideSetup};
use crate::recording::{Ended, Recording, RideRecorder};
use choice::{RideChoice, SwitchArgs, WorldMode};
use pages::Catalog;
use setup::RideSetup;

/// The ride being loaded, for the HUD ("Loading … ").
#[derive(Resource, Default, Debug, Clone, PartialEq)]
pub struct Loading(pub Option<String>);

/// The ride now: what it is, its package's road network (GPX import).
#[derive(Resource, Clone)]
pub struct CurrentRide {
    pub choice: RideChoice,
    pub world: Option<CurrentWorld>,
    /// The ride was switched in the app: R restarts this ride in the app
    /// (the process' command line would start the first one again).
    pub switched: bool,
}

/// The rider the start room opened with (spec 3.2.8): while
/// [`Args::name`] is theirs, the name follows the rider chosen in the room.
#[derive(Resource, Debug, Clone)]
pub struct RoomRider(pub String);

/// What is ridden now, for a console command; an answer without a ride
/// (the start room, spec 3.2.8).
fn current_ride(world: &World) -> Result<&CurrentRide, String> {
    world
        .get_resource::<CurrentRide>()
        .ok_or_else(|| ocw_ui::room::NOT_RIDING.into())
}

#[derive(Clone)]
pub struct CurrentWorld {
    pub spec: String,
    /// The package file (its folder's `routes/` holds the studio's
    /// routes, spec 16H Q19).
    pub file: Option<PathBuf>,
    /// The package's own name (route files name it).
    pub name: String,
    pub routes: Vec<world::RouteInfo>,
    pub net: Option<std::sync::Arc<ocw_world::RoadNetwork>>,
    /// The projection of the package's metres (spec 4.7.3 KP).
    pub projection: ocw_world::geo::Projection,
    /// What World → About this world shows.
    pub details: world::WorldDetails,
}

/// Keeps the lists' units (setting `display.units`).
fn catalog_units(units: Option<Res<Units>>, catalog: Option<ResMut<RideCatalog>>) {
    if let (Some(u), Some(mut c)) = (units, catalog)
        && c.0.units != *u
    {
        c.0.units = *u;
    }
}

/// The lists of the Ride and Navi pages, read when the menu opens.
#[derive(Resource, Default)]
pub struct RideCatalog(pub Catalog);

/// A switch being loaded: the options of the new ride and the result;
/// `follow`: the server switched the world (join again on its link,
/// check the package's hash).
#[derive(Resource, Default)]
pub(crate) struct Pending(pub(crate) Option<Load>);

/// A ride being loaded ([`Pending`]).
pub(crate) struct Load {
    done: Mutex<Receiver<Loaded>>,
    follow: Option<Follow>,
    /// What is loaded, for the start room's strip.
    pub(crate) place: String,
    progress: progress::Progress,
    /// What it gave, while the ride's cover comes up over the room.
    got: Mutex<Option<Loaded>>,
    /// The frames drawn since then ([`COVER_FRAMES`]).
    covered: u8,
}

/// The frames a ride out of the start room waits with its cover up before
/// the world is built (spec 3.2.8): that frame takes 2 – 3 s with a large
/// world, and a cover inserted only then stood under a still picture of the
/// room. Two reach the screen for certain (the drawing runs one behind).
const COVER_FRAMES: u8 = 3;

/// The step of a load that is done ([`progress::Step`]).
const LOADED: &str = "ready";

type Loader = dyn Fn(&Args) -> Result<RideSetup, String> + Send + Sync;

/// Another loader than [`setup::build`] (tests: a slow or failing one).
#[derive(Resource, Clone)]
pub(crate) struct LoaderFor(pub std::sync::Arc<Loader>);

/// A world change of the server being followed, a join or a host start.
#[derive(Debug, Clone, PartialEq)]
struct Follow {
    name: String,
    /// The SHA-256 of the server's package (empty: not known).
    sha256: Vec<u8>,
    /// The server's road graph (a join): the package loaded here must
    /// have the same.
    graph_hash: Option<u64>,
    then: Then,
    /// What to say instead of "install the same package" when the copy
    /// differs (a grid world: the version and where it is).
    hint: Option<String>,
}

/// What a loaded ride is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Then {
    /// The host switched the world: join again on the same connection.
    Follow,
    /// Ride → Join: ride on the probe's server ([`join`]).
    Join,
    /// Ride → Host a ride: ride on the hosted server ([`host`]).
    Host,
    /// A start picked in World → Where to ride ([`begin_alone`]): off the
    /// server the rider is on, once it has loaded.
    Alone,
}

/// Package summaries of the world list (read again only for changed files).
#[derive(Resource, Default)]
struct WorldMemo(ocw_worldstore::discover::SummaryMemo);

/// The options of a new ride and what loading them gave.
type Loaded = (Args, Result<RideSetup, String>);

/// Inserts the resources of a loaded ride (replacing or removing the old
/// ones): world info and render world, free ride, the current ride.
pub fn insert_setup(world: &mut World, setup: RideSetup) {
    let switched = world
        .get_resource::<CurrentRide>()
        .is_some_and(|c| c.switched);
    let mut current = CurrentRide {
        choice: setup.choice,
        world: None,
        switched,
    };
    match setup.free {
        Some(f) => world.insert_resource(f),
        None => {
            world.remove_resource::<FreeRideSetup>();
        }
    }
    match setup.world {
        Some(w) => {
            current.world = Some(CurrentWorld {
                spec: w.info.spec.clone(),
                file: Some(w.info.file.clone()),
                name: w.render.home().name.clone(),
                routes: w.routes,
                net: w.net,
                projection: w.projection,
                details: w.details,
            });
            let grid = w.info.grid.is_some();
            world.insert_resource(w.info);
            world.insert_resource(w.render);
            if grid {
                remember_grid(world, &current);
            }
            // The streamed home package (spec 4.7.4 S-1); the old ride's
            // stream (its tile thread) ends with it.
            match w.stream {
                Some(s) => world.insert_resource(s),
                None => {
                    world.remove_resource::<crate::world_stream::DesktopStream>();
                }
            }
        }
        None => remove_world(world),
    }
    world.insert_resource(current);
}

/// No world any more: the package, and its stream with the tile thread.
fn remove_world(world: &mut World) {
    world.remove_resource::<crate::worlds::WorldInfo>();
    world.remove_resource::<ocw_render::package::PackageWorld>();
    world.remove_resource::<crate::world_stream::DesktopStream>();
}

/// The system's data folder for what is not the user's (spec 3.2.4a: the
/// host's certificate, diagnostic reports): `<data dir>/ocw`;
/// `OCW_DATA_DIR` overrides it.
pub fn system_data_dir() -> Option<PathBuf> {
    match std::env::var_os(ocw_worldstore::home::ENV_DATA) {
        Some(d) => Some(PathBuf::from(d)),
        None => Some(dirs::data_dir()?.join("ocw")),
    }
}

/// Where imported routes are saved: `~/OCW/Routes` (spec 3.2.4a;
/// `OCW_DATA_DIR` overrides it with its `routes`).
pub fn routes_dir() -> Option<PathBuf> {
    Some(ocw_worldstore::home::UserDirs::resolve()?.routes)
}

/// The user's routes folder for this app: [`RoutesDirFor`] when set (tests:
/// a scratch folder), else [`routes_dir`].
pub fn user_routes_dir(world: &World) -> Option<PathBuf> {
    match world.get_resource::<RoutesDirFor>() {
        Some(d) => Some(d.0.clone()),
        None => routes_dir(),
    }
}

/// Another routes folder than the OCW folder's (tests: a scratch folder;
/// the GPX import of Host a ride, the joined routes and *Save this route*
/// use it).
#[derive(Resource, Debug, Clone)]
pub struct RoutesDirFor(pub PathBuf);

/// Directories searched for world package files: next to the app (the
/// kiosk installs one there), `data/` and `data/pilot/` of the working
/// directory (development), the directory of the package ridden now.
fn world_dirs(args: &Args) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        dirs.push(d);
    }
    dirs.push(PathBuf::from("data"));
    dirs.push(PathBuf::from("data/pilot"));
    if let Some(w) = &args.world
        && let Some(parent) = Path::new(w).parent()
        && Path::new(w).is_file()
    {
        dirs.push(parent.to_path_buf());
    }
    dirs
}

/// GPX files offered for import: `~/OCW/Routes` (spec 3.2.4a) and
/// Downloads.
fn gpx_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = routes_dir().into_iter().collect();
    dirs.extend(dirs::download_dir());
    dirs
}

/// Where and how worlds are looked for: the cache, the package ridden now
/// (or `--world`) and the files next to it, the data directories.
pub(crate) fn discovery(
    args: &Args,
    current: Option<&CurrentRide>,
) -> ocw_worldstore::discover::Discovery {
    let opts = crate::worlds::load_options(args).ok();
    let given = current
        .and_then(|c| c.world.as_ref().map(|w| w.spec.clone()))
        .or_else(|| args.world.clone());
    ocw_worldstore::discover::Discovery {
        cache: crate::worlds::cache(args),
        given,
        dirs: world_dirs(args),
        trust: opts.as_ref().map(|o| o.trust.clone()).unwrap_or_default(),
        now_unix_s: ocw_worldstore::now_unix_s(),
        allow_unsigned: args.allow_unsigned,
        require_signed: args.require_signed,
    }
}

/// The worlds of `--streamed-world` (spec 4.7.4 *Streaming pilot*); a
/// malformed one and a published per-region grid (gone, spec 4.7.5) are
/// left out with a warning.
pub(crate) fn streamed_worlds(args: &Args) -> Vec<ocw_worldstore::discover::StreamedWorld> {
    args.streamed_world
        .iter()
        .filter_map(
            |t| match ocw_worldstore::discover::StreamedWorld::parse(t) {
                Ok(w) if ocw_worldstore::retired::is_published_grid(&w.url) => {
                    warn!("--streamed-world {t}: {}", ocw_worldstore::retired::GONE);
                    None
                }
                Ok(w) => Some(w),
                Err(e) => {
                    warn!("--streamed-world {e}");
                    None
                }
            },
        )
        .collect()
}

/// The grid version the ride now opened (spec 4.7.4): its pinned spec,
/// name, zone and the routes its blocks carry; `None` off a grid.
fn grid_now(world: &World, cur: Option<&CurrentRide>) -> Option<ocw_worldstore::grids::GridWorld> {
    let info = world.get_resource::<crate::worlds::WorldInfo>()?;
    let id = info.grid.as_ref()?;
    let w = cur?.world.as_ref()?;
    let root = (!id.root_sha256.is_empty()).then(|| {
        id.root_sha256
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    });
    ocw_worldstore::grids::GridWorld::opened(
        &info.spec,
        &w.name,
        &id.version,
        &id.zone,
        root,
        w.routes.iter().map(|r| r.name.clone()).collect(),
    )
}

/// The list of the grid versions rides opened on this device (none in
/// unit tests without their own world cache).
fn known_grids(args: &Args) -> Option<ocw_worldstore::grids::KnownGrids> {
    if cfg!(test) && args.world_cache.is_none() {
        return None;
    }
    Some(ocw_worldstore::grids::KnownGrids::in_cache(
        crate::worlds::cache(args).root(),
    ))
}

/// Remembers the grid version the ride now opened (with its routes), so
/// Host a ride and the World menu offer it later, offline too.
fn remember_grid(world: &World, current: &CurrentRide) {
    let Some(g) = grid_now(world, Some(current)) else {
        return;
    };
    let Some(known) = world.get_resource::<Args>().and_then(known_grids) else {
        return;
    };
    if let Err(e) = known.remember(g) {
        warn!("cannot remember the grid world: {e}");
    }
}

/// The streamed grid worlds this app knows (spec 4.7.4): the one ridden
/// now, those kept on this device, the grids of `--streamed-world`.
fn grid_worlds(
    world: &World,
    args: &Args,
    cur: Option<&CurrentRide>,
) -> Vec<ocw_worldstore::grids::GridWorld> {
    let stream_dir = crate::worlds::cache(args)
        .root()
        .join(ocw_worldstore::stream::disk::STREAM_DIR);
    // A kept grid's route list: from the root kept with it (spec 4.7.4
    // *The route list in the root*; none in roots signed before v9.97).
    let kept: Vec<_> = known_grids(args)
        .map(|k| k.load())
        .unwrap_or_default()
        .into_iter()
        .map(|g| match (&g.root_sha256, g.route_list.is_empty()) {
            (Some(sha), true) => {
                let list =
                    ocw_worldstore::stream::file::kept_root_routes(&stream_dir, sha, &g.spec)
                        .unwrap_or_default();
                g.with_route_list(list)
            }
            _ => g,
        })
        .collect();
    // A listed grid no ride opened: the route list of its root, once read
    // ([`GridRoots`]).
    let roots = world.get_resource::<GridRoots>();
    let listed: Vec<_> = streamed_worlds(args)
        .iter()
        .filter_map(|s| {
            ocw_worldstore::grids::GridWorld::listed(&s.name, &s.url, s.route.as_deref())
        })
        .map(|g| match roots.and_then(|r| r.got.get(&g.spec)) {
            Some(Ok(root)) => g.with_root(root),
            _ => g,
        })
        .collect();
    ocw_worldstore::grids::listing(grid_now(world, cur), &kept, &listed)
}

/// A root read for its route list: (spec, the list or why not).
type RootRead = (
    String,
    Result<ocw_worldstore::stream::grid::RootRoutes, String>,
);

/// The roots of the listed grids no ride opened, read off the frame for
/// their route lists (spec 4.7.4 *The route list in the root*): Ride →
/// Host a ride and the World menu list their routes before any graph
/// block is fetched.
#[derive(Resource, Default)]
pub struct GridRoots {
    /// By spec: the root's route list, or why it could not be read.
    pub got: std::collections::BTreeMap<
        String,
        Result<ocw_worldstore::stream::grid::RootRoutes, String>,
    >,
    pending: std::collections::BTreeSet<String>,
    inbox: Option<(std::sync::mpsc::Sender<RootRead>, Mutex<Receiver<RootRead>>)>,
}

impl GridRoots {
    /// Whether no root is being read.
    #[cfg(test)]
    pub fn idle(&self) -> bool {
        self.pending.is_empty()
    }
}

/// Starts reading the roots of the listed grids whose route list is not
/// known yet (each once per run).
fn read_grid_roots(world: &mut World, grids: &[ocw_worldstore::grids::GridWorld]) {
    let args = world.resource::<Args>().clone();
    world.init_resource::<GridRoots>();
    let mut roots = world.resource_mut::<GridRoots>();
    for g in grids {
        if g.origin != ocw_worldstore::grids::GridOrigin::Listed
            || !g.route_list.is_empty()
            || roots.got.contains_key(&g.spec)
            || roots.pending.contains(&g.spec)
        {
            continue;
        }
        let tx = roots
            .inbox
            .get_or_insert_with(|| {
                let (tx, rx) = std::sync::mpsc::channel();
                (tx, Mutex::new(rx))
            })
            .0
            .clone();
        roots.pending.insert(g.spec.clone());
        let (spec, args) = (g.spec.clone(), args.clone());
        std::thread::spawn(move || {
            let got = crate::world_stream::grid_root_routes(&args, &spec);
            let _ = tx.send((spec, got));
        });
    }
}

/// Takes the roots read; the lists are read again when one arrived.
fn finish_grid_roots(world: &mut World) {
    let got: Vec<_> = {
        let Some(roots) = world.get_resource::<GridRoots>() else {
            return;
        };
        let Some((_, rx)) = &roots.inbox else {
            return;
        };
        let rx = rx.lock().expect("not poisoned");
        rx.try_iter().collect()
    };
    if got.is_empty() {
        return;
    }
    {
        let mut roots = world.resource_mut::<GridRoots>();
        for (spec, r) in got {
            match &r {
                Ok(root) => info!(
                    "grid {spec}: {} routes listed in its root (version {})",
                    root.routes.len(),
                    root.version
                ),
                Err(e) => warn!("grid {spec}: its root's route list: {e}"),
            }
            roots.pending.remove(&spec);
            roots.got.insert(spec, r);
        }
    }
    refresh_catalog(world);
}

/// Reads the Ride / Navi lists again (directories, cache, rides).
pub fn refresh_catalog(world: &mut World) {
    let args = world.resource::<Args>().clone();
    let current = world.get_resource::<CurrentRide>().cloned();
    let here = world.get_resource::<ClientState>().and_then(|c| {
        let c = &c.0;
        c.rider_id()?;
        let p = c.track().sample(c.state().distance).position;
        Some((p[0], p[2]))
    });
    let rides_dir = world
        .get_resource::<Recording>()
        .and_then(|r| r.dir.clone());
    let grids = grid_worlds(world, &args, current.as_ref());
    read_grid_roots(world, &grids);
    let found = {
        let d = discovery(&args, current.as_ref());
        world.init_resource::<WorldMemo>();
        let mut memo = world.resource_mut::<WorldMemo>();
        let found = ocw_worldstore::discover::discover(&d, &mut memo.0);
        let found = ocw_worldstore::discover::with_streamed(found, &streamed_worlds(&args));
        ocw_worldstore::discover::with_grids(found, &grids)
    };
    let mut c = Catalog {
        worlds: found,
        grids,
        gpx: catalog::gpx_files(&gpx_dirs()),
        workouts: crate::workout::catalog(crate::workout::workouts_dir().as_deref()),
        workout_now: world
            .get_resource::<crate::workout::Workouts>()
            .and_then(|w| w.0.now()),
        here,
        // The shared ride's route, to save (spec 2.7 G5 (b)).
        shared_route: gpx_host::shared_route_row(world),
        ..Catalog::default()
    };
    if let Some(dir) = &rides_dir {
        let sync =
            crate::strava::sync::SyncState::load(&dir.join("strava-sync.toml")).unwrap_or_default();
        c.rides = catalog::recent_rides(dir, &sync, 20);
    }
    if let Some(cur) = current {
        if let Some(w) = &cur.world {
            // Its routes come with the world; the user's from the folder
            // next to the package and the data directory (spec 16H Q19).
            let data = user_routes_dir(world);
            let dirs = catalog::route_dirs(w.file.as_deref(), data.as_deref());
            // A route imported from a GPX on an older version of this
            // world is matched again from its GPX (spec 2.7, G6).
            let version = world
                .get_resource::<crate::worlds::WorldInfo>()
                .and_then(|i| i.grid.as_ref())
                .map(|g| g.version.clone());
            let rematch = catalog::Rematch {
                version: version.as_deref(),
                projection: w.projection,
            };
            let scan =
                catalog::scan_user_routes_with(&dirs, &w.name, w.net.as_deref(), Some(&rematch));
            c.user_routes = scan.routes;
            c.skipped_routes = scan.skipped;
            // The route library's routes of this world (spec 2.7), from
            // the cached routes.json; a package route's twin is left out.
            let names: Vec<&str> = w.routes.iter().map(|r| r.name.as_str()).collect();
            c.library_routes = library::entries(&args, &w.details.id, &names);
            c.library_error = world
                .get_resource::<library::LibraryDownload>()
                .and_then(|d| d.error.clone());
            c.world = Some(world::loaded_world(w));
        }
        c.current = Some(cur.choice);
    }
    world.insert_resource(RideCatalog(c));
}

pub struct RidePlugin;

impl Plugin for RidePlugin {
    fn build(&self, app: &mut App) {
        // (None in the start room, spec 3.2.8: nothing is ridden.)
        if !app.world().contains_resource::<CurrentRide>() && !ocw_ui::room::in_room(app.world()) {
            // Apps (tests) that set the ride up without `insert_setup`.
            let choice = RideChoice::from_args(app.world().resource::<Args>());
            app.insert_resource(CurrentRide {
                choice,
                world: None,
                switched: false,
            });
        }
        app.init_resource::<Loading>()
            .init_resource::<Pending>()
            .init_resource::<progress::Gate>()
            .init_resource::<PendingFollow>()
            .init_resource::<RideCatalog>()
            .init_resource::<WorldMemo>()
            .init_resource::<SharedRestart>()
            .add_systems(Startup, refresh_catalog)
            .add_systems(Update, catalog_units)
            .add_systems(Update, (finish_shared_restart, finish_grid_roots))
            // The switch despawns the old world's scene: in `PreUpdate`
            // (like the browser's `stream_world`), so no system of `Update`
            // has commands for the old scene's entities pending when it
            // runs (a ground-detail mesh was inserted into a despawned
            // chunk once, 2026-11-27; spec 3.2.1 *World switch and
            // streaming*).
            .add_systems(PreUpdate, (follow_world_change, finish_switch))
            .add_systems(Update, refresh_on_menu_open);
        register_commands(app);
        world::register_commands(app);
        join::build(app);
        public::build(app);
        streamed::build(app);
        host::build(app);
        again::build(app);
        ahead::build(app);
        room::build(app);
        gpx_host::build(app);
        library::build(app);
    }
}

/// Reads the lists again when the menu opens.
fn refresh_on_menu_open(world: &mut World, mut was_open: Local<bool>) {
    let open = world
        .get_resource::<crate::menu::MenuState>()
        .is_some_and(|m| m.menu.on_a_page());
    if open && !*was_open {
        library::refresh_index(world);
        refresh_catalog(world);
    }
    *was_open = open;
}

/// Starts loading `choice` on a background thread (the ride goes on); on
/// a remote server asks the server to switch instead (see the module docs).
pub fn begin_switch(world: &mut World, choice: RideChoice) -> Result<String, String> {
    let again = choice.to_line();
    begin_switch_as(world, choice, again)
}

/// [`begin_switch`]; `again`: the line that starts it once the world's key
/// is trusted.
fn begin_switch_as(world: &mut World, choice: RideChoice, again: String) -> Result<String, String> {
    let choice = match retired::place(world, choice, retired::Hint::default(), &again)? {
        retired::Placed::Ride(c) => c,
        retired::Placed::Asked(said) => return Ok(said),
    };
    if let Some(asked) = may_begin(world, &choice, again)? {
        return Ok(asked);
    }
    if world.resource::<Args>().server.is_some() {
        return ask_server(world, &choice);
    }
    start_load(world, choice, None)
}

/// Starts loading `choice` for a ride alone, also from a shared ride (its
/// host or a guest; spec 3.2.1 *A start picked in a shared ride*): the
/// server is not asked. The shared ride goes on, connected, until the new
/// ride has loaded, and stays when it does not load. `again`: the line that
/// starts it once the world's key is trusted.
pub fn begin_alone(world: &mut World, choice: RideChoice, again: String) -> Result<String, String> {
    let choice = match retired::place(world, choice, retired::Hint::default(), &again)? {
        retired::Placed::Ride(c) => c,
        retired::Placed::Asked(said) => return Ok(said),
    };
    if let Some(asked) = may_begin(world, &choice, again)? {
        return Ok(asked);
    }
    if world.resource::<Args>().server.is_none() {
        return start_load(world, choice, None);
    }
    let follow = Follow {
        name: choice.describe(),
        sha256: Vec::new(),
        graph_hash: None,
        then: Then::Alone,
        hint: None,
    };
    start_load(world, choice, Some(follow))
}

/// What every switch checks first: the trust dialog of an unknown key (its
/// answer is given back, `again` runs after it), and no switch while
/// hosting.
fn may_begin(
    world: &mut World,
    choice: &RideChoice,
    again: String,
) -> Result<Option<String>, String> {
    // A world signed by a user key nobody here trusts (spec §4.7 *User
    // keys*): the trust dialog first; this line runs again once the user
    // trusted the key (or chose Load once).
    if let RideChoice::World { world: spec, .. } = choice {
        let opts = crate::worlds::load_options(world.resource::<Args>())?;
        match ocw_worldstore::consent_needed(spec, &opts) {
            Ok(Some(request)) => {
                return Ok(Some(ocw_ui::trust::ask(
                    world,
                    request,
                    Some(again),
                    None,
                    false,
                )));
            }
            Ok(None) | Err(ocw_worldstore::LoadError::NotFound(..)) => {}
            Err(e) => return Err(format!("REFUSED: {e}")),
        }
    }
    if world.contains_resource::<host::Hosting>() {
        return Err("you host a shared ride: stop hosting first (Ride -> Stop hosting)".into());
    }
    Ok(None)
}

/// What the server is asked for: the package (its id, or the file name of
/// a local build) and the route (`None`: a free ride). A streamed world has
/// no name a server knows (it was asked for `root.json#32N` once and
/// refused it).
pub fn server_request(
    worlds: &[ocw_worldstore::discover::WorldEntry],
    choice: &RideChoice,
) -> Result<(String, Option<String>), String> {
    let RideChoice::World { world, mode } = choice else {
        return Err(
            "a shared ride rides world packages; test routes and route files only alone".into(),
        );
    };
    let route = match mode {
        WorldMode::FreeRide { .. } => None,
        WorldMode::Route(r) if std::path::Path::new(r).is_file() => {
            return Err(
                "your own routes are not on the server; choose a route of the package".into(),
            );
        }
        WorldMode::Route(r) => Some(r.clone()),
        _ => return Err("a shared ride takes a free ride or a route of the package".into()),
    };
    let entry = worlds
        .iter()
        .flat_map(ocw_worldstore::discover::WorldEntry::members)
        .find(|e| e.spec == *world);
    let name = match entry {
        Some(e) if !e.id.starts_with("local/") => e.id.clone(),
        Some(e) => e
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map_or_else(|| e.name.clone(), |n| n.to_string_lossy().into_owned()),
        None if is_streamed_spec(world) => {
            return Err(
                "the server cannot switch to a streamed world; ride there alone (World -> Where to ride)"
                    .into(),
            );
        }
        None => std::path::Path::new(world)
            .file_name()
            .map_or_else(|| world.clone(), |n| n.to_string_lossy().into_owned()),
    };
    Ok((name, route))
}

/// Whether `spec` is a streamed world: a URL, or a grid's or the earth's
/// root (also a file of this computer) with its zone or start.
fn is_streamed_spec(spec: &str) -> bool {
    use ocw_worldstore::stream::grid;
    let (_, zone, start) = grid::split_suffix(spec);
    spec.contains("://") || zone.is_some() || start.is_some() || grid::is_grid_url(spec)
}

/// A shared ride: the host asks the server to switch (it checks again).
fn ask_server(world: &mut World, choice: &RideChoice) -> Result<String, String> {
    let client = &world
        .get_resource::<ClientState>()
        .ok_or(ocw_ui::room::NOT_RIDING)?
        .0;
    if !client.may_switch_world() {
        return Err(format!(
            "{} sets the world of this shared ride",
            client.world_control()
        ));
    }
    let worlds = world.resource::<RideCatalog>().0.worlds.clone();
    let (name, route) = server_request(&worlds, choice)?;
    // A free ride from a point picked on the globe (spec 3.2.1 *Start
    // point on the globe*): the server starts it on the road nearest it.
    let start = match choice {
        RideChoice::World {
            mode: WorldMode::FreeRide { start: Some(at) },
            ..
        } => match *at {
            StartAt::Local(p) => Some(p),
            StartAt::LatLon(..) => {
                return Err(
                    "a shared ride cannot start at a picked place of this older world".into(),
                );
            }
        },
        _ => None,
    };
    world
        .resource::<connection::Link>()
        .send_bytes(ocw_protocol::encode(&ocw_protocol::world_request_at(
            &name,
            route.as_deref(),
            start,
        )));
    world.resource_mut::<ClientState>().0.asked_world();
    info!(world = %name, ?route, ?start, "asked the server to switch the world");
    Ok(format!(
        "asked the server to ride {name}; everyone joins again when it has loaded it"
    ))
}

/// A shared ride on a library route (spec 2.7 Q2 (a)): the host's app
/// matched it onto the package (`edges`) and asks the server to ride that
/// edge list on the package `spec` (it checks it against its own; every
/// rider gets the same edges with the session).
pub(super) fn ask_server_edges(
    world: &mut World,
    spec: &str,
    edges: ocw_protocol::v1::RouteEdges,
) -> Result<String, String> {
    let client = &world
        .get_resource::<ClientState>()
        .ok_or(ocw_ui::room::NOT_RIDING)?
        .0;
    if !client.may_switch_world() {
        return Err(format!(
            "{} sets the route of this shared ride",
            client.world_control()
        ));
    }
    let worlds = world.resource::<RideCatalog>().0.worlds.clone();
    let (name, _) = server_request(
        &worlds,
        &RideChoice::World {
            world: spec.to_owned(),
            mode: WorldMode::FreeRide { start: None },
        },
    )?;
    let route = edges.name.clone();
    let steps = edges.steps.len();
    world
        .resource::<connection::Link>()
        .send_bytes(ocw_protocol::encode(&ocw_protocol::world_request_edges(
            &name, edges,
        )));
    world.resource_mut::<ClientState>().0.asked_world();
    info!(world = %name, %route, steps, "asked the server to ride a library route");
    Ok(format!(
        "asked the server to ride {route} on {name}; everyone joins again when it has loaded it"
    ))
}

/// The server switched the world (a shared ride): load the same package
/// from what is installed here and join again on the same connection.
fn follow_world_change(world: &mut World) {
    // While another ride loads the change waits: a ride alone leaves the
    // shared ride, and one that does not load follows the host after all.
    if world.resource::<Pending>().0.is_some() {
        return;
    }
    let Some(change) = world
        .get_resource_mut::<connection::WorldChangeInbox>()
        .and_then(|mut i| i.0.take())
    else {
        return;
    };
    refresh_catalog(world);
    let worlds = world.resource::<RideCatalog>().0.worlds.clone();
    let found = worlds
        .iter()
        .flat_map(ocw_worldstore::discover::WorldEntry::members)
        .filter(|e| e.is_rideable())
        .find(|e| {
            (e.id == change.package_id && e.version == change.version)
                || (change.package_id.starts_with("local/")
                    && e.summary
                        .as_ref()
                        .is_some_and(|s| Some(&s.name) == change.world.as_ref().map(|w| &w.name)))
        });
    let Some(entry) = found else {
        let msg = format!(
            "The host rides {} ({} v{}), which is not installed here",
            change.name, change.package_id, change.version
        );
        warn!("{msg}");
        world.resource_mut::<ConsoleState>().print(msg.clone());
        show_app_message(world, msg);
        return;
    };
    // A route the host sent as an edge list (spec 2.7 Q2 (a)): ridden
    // from a route file of those edges, not looked up in the package.
    let sent = match &change.route_edges {
        Some(edges) => {
            let args = world.resource::<Args>().clone();
            let package = change
                .world
                .as_ref()
                .map(|w| (w.name.as_str(), w.graph_hash));
            match library::keep_sent_route(&args, edges, package) {
                Ok(file) => Some(file),
                Err(e) => {
                    warn!("the host's route: {e}");
                    world
                        .resource_mut::<ConsoleState>()
                        .print(format!("The host's route could not be kept: {e}"));
                    return;
                }
            }
        }
        None => None,
    };
    let choice = RideChoice::World {
        world: entry.spec.clone(),
        mode: match sent {
            Some(file) => WorldMode::Route(file.to_string_lossy().into_owned()),
            None if change.route.is_empty() => WorldMode::FreeRide { start: None },
            None => WorldMode::Route(change.route.clone()),
        },
    };
    // The host chose a world signed by a user key nobody here trusts
    // (spec §4.7 *User keys*): ask; declining leaves the shared ride.
    let opts = crate::worlds::load_options(world.resource::<Args>());
    match opts.map(|o| ocw_worldstore::consent_needed(&entry.spec, &o)) {
        Ok(Ok(Some(request))) => {
            let msg = ocw_ui::trust::ask(
                world,
                request,
                Some("world follow".into()),
                Some("world leave".into()),
                true,
            );
            world.insert_resource(PendingFollow(Some(change)));
            world.resource_mut::<ConsoleState>().print(msg);
            return;
        }
        Ok(Ok(None)) => {}
        Ok(Err(e)) => {
            // Damaged or tampered with: never ridden, the ride is left.
            let msg = format!(
                "The host rides {}, but your copy is refused: {e}",
                change.name
            );
            leave_with(world, msg);
            return;
        }
        Err(e) => warn!("world change: {e}"),
    }
    let follow = Follow {
        name: change.name.clone(),
        sha256: change.content_sha256.clone(),
        graph_hash: None,
        then: Then::Follow,
        hint: None,
    };
    if let Err(e) = start_load(world, choice, Some(follow)) {
        world
            .resource_mut::<ConsoleState>()
            .print(format!("cannot follow the world change: {e}"));
    }
}

/// The host's world change waiting for the trust dialog.
#[derive(Resource, Default)]
pub struct PendingFollow(pub Option<ocw_protocol::v1::WorldChange>);

/// `world follow`: the user trusted the key of the host's new world (or
/// chose Load once): follow the change now.
pub fn follow_after_trust(world: &mut World) -> Result<String, String> {
    let change = world
        .get_resource_mut::<PendingFollow>()
        .and_then(|mut p| p.0.take())
        .ok_or("no world change of the host is waiting")?;
    let name = change.name.clone();
    world
        .get_resource_mut::<connection::WorldChangeInbox>()
        .ok_or("not in a shared ride")?
        .0 = Some(change);
    Ok(format!("following the host to {name}"))
}

/// `world leave`: the user did not trust the key of the host's new world:
/// leave the shared ride and ride alone (the built-in loop).
pub fn leave_shared_ride(world: &mut World) -> Result<String, String> {
    let name = world
        .get_resource_mut::<PendingFollow>()
        .and_then(|mut p| p.0.take())
        .map_or_else(|| "its world".to_owned(), |c| c.name);
    Ok(leave_with(
        world,
        ocw_client::world_trust::leave_message(&name),
    ))
}

/// Leaves the shared ride with `why`: the connection ends, a solo ride on
/// the built-in loop starts (no world the user did not accept is ridden).
fn leave_with(world: &mut World, why: String) -> String {
    // Out of the start room: back there (spec 3.2.8).
    if ocw_ui::room::from_room(world) {
        warn!("{why} Back to the room.");
        let how = room::ToRoom {
            why: Some(why.clone()),
            ..Default::default()
        };
        room::to_room(world, how);
        return why;
    }
    world.resource_mut::<Args>().server = None;
    let msg = format!("{why} Riding alone on the built-in loop.");
    warn!("{msg}");
    world.resource_mut::<ConsoleState>().print(msg.clone());
    show_app_message(world, msg.clone());
    if let Err(e) = start_load(world, RideChoice::TestRoute("loop".into()), None) {
        warn!("cannot start the solo ride: {e}");
    }
    msg
}

/// Loads `choice` on a background thread.
fn start_load(
    world: &mut World,
    choice: RideChoice,
    follow: Option<Follow>,
) -> Result<String, String> {
    let args = world.resource::<Args>();
    if world.resource::<Pending>().0.is_some() {
        return Err("another ride is being loaded".into());
    }
    let mut new = args.clone();
    choice.apply_to(&mut new);
    if follow.as_ref().is_some_and(|f| f.then == Then::Alone) {
        off_the_server(&mut new);
    }
    let what = choice.describe();
    // Loaded ahead while the rider was in the start room?
    let (done, got, progress) = match ahead::take(world, &new) {
        Some(l) => l,
        None => {
            let (done, progress) = spawn_load(world, new, progress::Progress::default())?;
            (done, None, progress)
        }
    };
    let shown = streamed::place_label(world, &choice).unwrap_or_else(|| what.clone());
    let joins = follow
        .as_ref()
        .is_some_and(|f| matches!(f.then, Then::Join | Then::Follow));
    let place = streamed::strip_label(world, &choice, joins).unwrap_or_else(|| shown.clone());
    world.resource_mut::<Pending>().0 = Some(Load {
        done: Mutex::new(done),
        follow,
        place,
        progress,
        got: Mutex::new(got),
        covered: 0,
    });
    world.resource_mut::<Loading>().0 = Some(format!("Loading {shown} ..."));
    info!("ride switch: loading {what}");
    Ok(format!("loading {what}"))
}

/// Loads the ride of `new` on a thread, which says how far it is in
/// `progress`.
fn spawn_load(
    world: &World,
    new: Args,
    progress: progress::Progress,
) -> Result<(Receiver<Loaded>, progress::Progress), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let gate = world.resource::<progress::Gate>().clone();
    let loader = world.get_resource::<LoaderFor>().cloned();
    let looks = ocw_render::tiles_ahead::Looks::of(world);
    let p = progress.clone();
    std::thread::Builder::new()
        .name("ocw-ride-load".into())
        .spawn(move || {
            let Some(_pass) = gate.enter(&p) else {
                return;
            };
            let result = progress::with(&p, || {
                let mut setup = match &loader {
                    Some(l) => (l.0)(&new),
                    None => setup::build(&new),
                }?;
                progress::go_on()?;
                tiles::build(looks.as_ref(), &mut setup);
                Ok(setup)
            });
            progress::with(&p, || progress::step(LOADED));
            let _ = tx.send((new, result));
        })
        .map_err(|e| format!("cannot start loading: {e}"))?;
    Ok((rx, progress))
}

/// Applies a loaded switch (or reports why it failed; the ride goes on).
fn finish_switch(world: &mut World) {
    // A host start waits for its voice server and router ports (spec
    // §7.1.6 V2; never longer than their own time limits).
    let hosting = world
        .resource::<Pending>()
        .0
        .as_ref()
        .is_some_and(|l| l.follow.as_ref().is_some_and(|f| f.then == Then::Host));
    if hosting && !host::services_ready(world) {
        return;
    }
    let in_room = ocw_ui::room::in_room(world);
    let (result, follow) = {
        let mut pending = world.resource_mut::<Pending>();
        let Some(load) = pending.0.as_mut() else {
            return;
        };
        let had = load.got.get_mut().expect("not poisoned").take();
        let r = match had {
            Some(r) => r,
            None => match load.done.lock().expect("not poisoned").try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => (
                    Args::default_for_error(),
                    Err("the loading thread ended".into()),
                ),
            },
        };
        if in_room && r.1.is_ok() && load.covered < COVER_FRAMES {
            *load.got.get_mut().expect("not poisoned") = Some(r);
            load.covered += 1;
            if load.covered == 1 {
                room::cover(world);
            }
            return;
        }
        let follow = pending.0.take().and_then(|l| l.follow);
        (r, follow)
    };
    world.resource_mut::<Loading>().0 = None;
    // Following the server: the same package, byte for byte.
    let result = match (result, &follow) {
        ((args, Ok(setup)), Some(f)) if !f.sha256.is_empty() => {
            let ours = setup
                .world
                .as_ref()
                .map(|w| w.info.identity.content_hash.0.to_vec());
            if ours.as_deref() == Some(f.sha256.as_slice()) {
                (args, Ok(setup))
            } else {
                (
                    args,
                    Err(format!(
                        "your copy of {} differs from the server's (another version or build); {}",
                        f.name,
                        f.hint.as_deref().unwrap_or("install the same package")
                    )),
                )
            }
        }
        (r, _) => r,
    };
    // A join: the package's road graph must be the server's.
    let result = match (result, &follow) {
        ((args, Ok(setup)), Some(f)) if f.graph_hash.is_some() => {
            let ours = setup.free.as_ref().map(|fr| fr.net.fingerprint());
            if ours == f.graph_hash {
                (args, Ok(setup))
            } else {
                (
                    args,
                    Err(format!(
                        "your copy of {} differs from the server's (another version: its road graph is not the same); {}",
                        f.name,
                        (f.hint.as_deref())
                            .unwrap_or("install the package version the server rides")
                    )),
                )
            }
        }
        (r, _) => r,
    };
    let then = follow.as_ref().map(|f| f.then);
    match result {
        (mut args, Ok(setup)) => {
            let what = setup.choice.describe();
            let choice = setup.choice.clone();
            let ready = match then {
                Some(Then::Join) => join::take_link(world, &mut args),
                Some(Then::Host) => host::take_server(world),
                _ => Ok(()),
            };
            if let Err(e) = ready {
                warn!("ride switch: {e}");
                room::uncover(world);
                if ocw_ui::room::in_room(world) {
                    ocw_ui::room::failed(world, e.clone());
                }
                world.resource_mut::<ConsoleState>().print(e);
                return;
            }
            apply_switch_with(world, args, setup, then == Some(Then::Follow));
            info!("ride switch: riding {what}");
            if then == Some(Then::Alone) {
                join::left(world);
                world.resource_mut::<ConsoleState>().permission = Permission::Dev;
                info!("{}riding {what} alone", join::LEFT_MARK);
            }
            world
                .resource_mut::<ConsoleState>()
                .print(format!("riding {what}"));
            match then {
                Some(Then::Join) => join::switched(world),
                Some(Then::Host) => host::started(world),
                _ => {}
            }
            again::rode(world, &choice, then);
        }
        (_, Err(e)) if then == Some(Then::Join) => {
            room::uncover(world);
            join::load_failed(world, &e);
        }
        (_, Err(e)) if then == Some(Then::Host) => {
            host::load_failed(world, &e);
        }
        (_, Err(e)) => {
            warn!("ride switch: {e}");
            world
                .resource_mut::<ConsoleState>()
                .print(format!("ride switch failed: {e}"));
            let notice = load_failed_notice(&e);
            if ocw_ui::room::in_room(world) {
                // Why, in the room (spec 3.2.8).
                ocw_ui::room::failed(world, notice);
            } else if then == Some(Then::Alone) {
                let msg = format!("{notice}. You are still in the shared ride.");
                ocw_ui::world_list::say(world, msg);
            } else {
                show_app_message(world, notice);
            }
        }
    }
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or(s)
}

/// Shows `msg` as the app's notice. Through the ride notices (shown for
/// a while by the HUD's message system, which writes
/// `RideView::app_message` every frame from the video and ride notices)
/// and in the view at once – a bare `app_message` was overwritten in the
/// next frame, so a failed switch never showed (seen with E4a's
/// "please update", spec 4.7.5).
fn show_app_message(world: &mut World, msg: impl Into<String>) {
    let msg = msg.into();
    world
        .get_resource_or_insert_with(crate::ride_file::RideNotice::default)
        .say(msg.clone());
    if let Some(mut v) = world.get_resource_mut::<RideView>() {
        v.app_message = Some(msg);
    }
}

/// The notice of a ride that did not load: a world for a newer app says
/// "This world needs Open Cycling World X.Y or newer – please update"
/// (spec 4.7.5 E4a), anything else "Could not load the ride: …".
pub(crate) fn load_failed_notice(e: &str) -> String {
    ocw_world::grid::format::update_notice(e)
        .unwrap_or_else(|| format!("Could not load the ride: {}", first_line(e)))
}

impl Args {
    /// Only used when the loading thread died (never sent its options).
    fn default_for_error() -> Self {
        use clap::Parser;
        Args::parse_from(["ocw-desktop"])
    }
}

/// Saves the ride so far like on exit (a ride under 5 min and 1 km is not
/// kept, with the note on the screen: spec 3.2.4a).
pub(crate) fn save_ride(world: &mut World) {
    match try_save_ride(world) {
        Ok(Ended::Short(note)) => crate::ride_file::notify(world, &note),
        Ok(_) => {}
        Err(e) => error!("cannot save ride: {e}"),
    }
}

/// [`save_ride`], saying what became of it; the caller tells the rider of a
/// short ride. `Err`: not written, the recording goes on with the ride.
fn try_save_ride(world: &mut World) -> Result<Ended, String> {
    if !world.get_resource::<Recording>().is_some_and(|r| r.enabled) {
        return Ok(Ended::Nothing);
    }
    // The FIT file and the training history (spec §14 Phase 7).
    let rule = crate::recording::keep_rule(world);
    let ended = crate::recording::save_now(world, rule)?;
    match &ended {
        Ended::Saved(path) => {
            info!(path = %path.display(), "ride saved");
            if let Some(s) = world.get_resource::<crate::strava::Strava>() {
                s.ride_saved();
            }
            world
                .resource_mut::<ConsoleState>()
                .print(format!("ride saved to {}", path.display()));
            // Whole rides never go to Strava (spec 2.8.1 Q6): no upload
            // notice at the end of a ride; a running Strava recording's
            // stop said where it goes.
        }
        Ended::Short(_) => {}
        Ended::Nothing => info!("nothing recorded"),
    }
    Ok(ended)
}

/// Starts a new session on the course ridden now (the same world, route
/// and render world): the ride so far is saved first. Leaving a shared
/// ride and stopping hosting come back here.
pub fn restart_alone(world: &mut World) {
    save_ride(world);
    {
        let mut args = world.resource_mut::<Args>();
        off_the_server(&mut args);
    }
    let route = world.resource::<RideView>().route.clone();
    clear_view(world);
    connection::start_session_with(world, route, false);
    if world
        .get_resource::<crate::menu::MenuState>()
        .is_some_and(|m| m.menu.is_open())
    {
        world.resource_mut::<ClientState>().0.hold_steering();
    }
    let name = world.resource::<ClientState>().0.course_name().to_string();
    if let Some(mut rec) = world.get_resource_mut::<Recording>() {
        rec.recorder = RideRecorder::new(name);
    }
    world.resource_mut::<ConsoleState>().permission = Permission::Dev;
}

/// The options of a ride alone.
fn off_the_server(args: &mut Args) {
    args.server = None;
    args.server_cert = None;
    args.insecure_dev = false;
}

/// Whether this ride is shared: joined (Ride -> Join, `--server`) or
/// hosted here. Its server owns the ride (spec 6.1).
pub fn on_shared_ride(world: &World) -> bool {
    world.contains_resource::<host::Hosting>() || world.resource::<Args>().server.is_some()
}

/// The server restarted the own ride (`Notice::Restarted`): set by the
/// connection, done by [`finish_shared_restart`].
#[derive(Resource, Default)]
pub struct SharedRestart(pub bool);

/// R on a shared ride (spec 6.1 *Restart on a server*): asks the server
/// to put the rider back at its start place. An older server cannot: the
/// rider is told (in the console and on the screen) to leave and join
/// again; nothing else changes.
pub fn restart_shared(world: &mut World) -> Result<String, String> {
    match world.resource::<ClientState>().0.restart_message() {
        Ok(msg) => {
            world.resource::<connection::Link>().send_bytes(msg);
            info!("asked the server to restart the ride");
            Ok("restarting at the start …".into())
        }
        Err(e) => {
            warn!("restart: {e}");
            show_app_message(world, format!("Restart: {e}"));
            Err(e)
        }
    }
}

/// The server restarted the own ride: the ride so far is saved (as on
/// exit; rides under a minute are dropped), a new recording and ride time
/// start; the session, devices, camera and modes stay.
fn finish_shared_restart(world: &mut World) {
    let Some(mut flag) = world.get_resource_mut::<SharedRestart>() else {
        return;
    };
    if !std::mem::take(&mut flag.0) {
        return;
    }
    save_ride(world);
    let name = world.resource::<ClientState>().0.course_name().to_string();
    if let Some(mut rec) = world.get_resource_mut::<Recording>() {
        rec.recorder = RideRecorder::new(name);
    }
    let now = world
        .get_resource::<Time>()
        .map_or(0.0, |t| t.elapsed_secs_f64());
    world.insert_resource(connection::SessionStart(now));
    info!("ride restarted at the server's start: a new recording");
    world
        .resource_mut::<ConsoleState>()
        .print("ride restarted at the start: a new recording".to_owned());
}

/// The view's riders, paths and event of the old session go.
fn clear_view(world: &mut World) {
    if let Some(mut v) = world.get_resource_mut::<RideView>() {
        v.riders.clear();
        v.paths.clear();
        v.junction = None;
        v.notice = None;
        v.route_status = None;
        v.position = None;
        v.event = None;
    }
}

/// The session rebuild (see the module docs), in one frame; `keep_link`:
/// join again on the remote server's connection (the server switched the
/// world).
fn apply_switch_with(world: &mut World, mut args: Args, mut setup: RideSetup, keep_link: bool) {
    // 1. The old ride is over (none out of the start room, spec 3.2.8).
    if ocw_ui::room::in_room(world) {
        room::cover(world);
    } else {
        save_ride(world);
    }
    if let Some(shown) = world.remove_resource::<RoomRider>() {
        // Out of the start room: its rider rides (a choice applies there at
        // once), under their own name unless `--name` gave another.
        if args.name == shown.0 {
            args.name = crate::settings::local_rider(world).name;
        }
    }
    // The rider chosen now (the Workshop's choice applies from the next
    // ride), unless the command line named one.
    else if let Some(mut p) = world.get_resource_mut::<crate::settings::RiderProfiles>()
        && args.rider.is_none()
    {
        let active = p.riders.active();
        if args.name == p.riding.name {
            args.name.clone_from(&active.name);
        }
        p.riding = active;
    }
    world.insert_resource(args);
    // 2. The new course.
    let route = setup.route.clone();
    let terrain = setup.terrain_base.clone();
    let tiles = setup.tiles.take();
    insert_setup(world, setup);
    world.resource_mut::<CurrentRide>().switched = true;
    let free_ride = world.contains_resource::<FreeRideSetup>();
    if let Some(mut v) = world.get_resource_mut::<RideView>() {
        v.route = route.clone();
        v.terrain_base = terrain;
        v.free_ride = free_ride;
        v.riders.clear();
        v.paths.clear();
        v.junction = None;
        v.notice = None;
        v.route_status = None;
        v.position = None;
        // A running event ends with its session (server and client are new).
        v.event = None;
    }
    // A change of the old ride's server does not reach the new one.
    if !keep_link && let Some(mut i) = world.get_resource_mut::<connection::WorldChangeInbox>() {
        i.0 = None;
    }
    // 3. A new session (the old server thread ends with its link).
    connection::start_session_with(world, route, keep_link);
    if world
        .get_resource::<crate::menu::MenuState>()
        .is_some_and(|m| m.menu.is_open())
    {
        world.resource_mut::<ClientState>().0.hold_steering();
    }
    // 4. A new recording, the new world drawn.
    let name = world.resource::<ClientState>().0.course_name().to_string();
    if let Some(mut rec) = world.get_resource_mut::<Recording>() {
        rec.recorder = RideRecorder::new(name);
    }
    ocw_render::rebuild_scene(world);
    if let Some(t) = tiles {
        ocw_render::tiles_ahead::give(world, t);
    }
    refresh_catalog(world);
}

/// The off-road rule of the GPX import (spec 2.7 Q3 (d)): the settings
/// `route.offroad_min_m` / `route.offroad_away_m` (Navi → GPX import).
pub fn import_rule(world: &World) -> ocw_world::OffRoadRule {
    world
        .get_resource::<ocw_ui::settings::UserSettings>()
        .map(|s| ocw_client::settings::off_road_rule(&s.settings))
        .unwrap_or_default()
}

/// `ride.import-gpx FILE [--ride] [--offroad-min M] [--offroad-away M]`:
/// matches the GPX file onto the loaded package's road graph (spec §2.7)
/// with the off-road rule `rule` (2.7 Q3 (d); the import dialog's,
/// [`import_rule`]) and saves it as an `ocw-graph-route` file of the user
/// (`<data dir>/ocw/routes/`, the rule stored in it), listed under Navi →
/// Routes; `--ride` rides it at once. Its off-road parts get the world's
/// heights and the trees beside them (the line bends round them, 2.7 Q2
/// (c)); the report lists an off-road start or end and the trees it
/// cannot clear.
#[cfg(test)]
pub fn import_gpx(
    world: &mut World,
    file: &Path,
    dir: &Path,
    ride: bool,
    rule: ocw_world::OffRoadRule,
) -> Result<String, String> {
    let opts = ocw_world::gpx_import::ImportOptions {
        rule,
        ..Default::default()
    };
    import_gpx_with(world, file, dir, ride, &opts, None)
}

/// The grid worlds a GPX is imported onto (spec 2.7 *GPX routes for hosted
/// rides*): `explicit` (`--grid`) alone; else, on a streamed grid ride or
/// without any world loaded, the grid ridden now, then those kept on this
/// device and those of `--streamed-world`; `None` on a world package.
pub(super) fn grid_import_specs(world: &World, explicit: Option<String>) -> Option<Vec<String>> {
    if let Some(g) = explicit {
        return Some(vec![g]);
    }
    let cur = world.get_resource::<CurrentRide>();
    let on_grid = world
        .get_resource::<crate::worlds::WorldInfo>()
        .is_some_and(|i| i.grid.is_some());
    let none = cur.is_none_or(|c| c.world.is_none());
    if !on_grid && !none {
        return None;
    }
    let args = world.get_resource::<Args>()?;
    let mut specs: Vec<String> = grid_worlds(world, args, cur)
        .into_iter()
        .map(|g| g.spec)
        .collect();
    // The ride's own spec first, as it was given.
    if on_grid && let Some(w) = cur.and_then(|c| c.world.as_ref()) {
        specs.retain(|s| *s != w.spec);
        specs.insert(0, w.spec.clone());
    }
    (!specs.is_empty()).then_some(specs)
}

/// `ride.import-gpx` with all the import's choices (spec 2.7 *GPX routes for
/// hosted rides*): on a streamed grid world – the one ridden, `grid`, or a
/// grid kept on this device when no world is loaded – only the graph
/// blocks the track crosses are fetched; the route is cut where it leaves
/// the world (G2), trimmed near home (G3, `opts.trim_near_home`) and
/// saved with the stripped GPX beside it (G6: matched again when the
/// world has a new version, [`catalog::scan_user_routes_with`]).
pub fn import_gpx_with(
    world: &mut World,
    file: &Path,
    dir: &Path,
    ride: bool,
    opts: &ocw_world::gpx_import::ImportOptions,
    grid: Option<String>,
) -> Result<String, String> {
    if grid
        .as_deref()
        .is_some_and(ocw_worldstore::retired::is_published_grid)
    {
        return Err(ocw_worldstore::retired::GONE.into());
    }
    if let Some(specs) = grid_import_specs(world, grid) {
        return import_gpx_on_grid(world, file, dir, ride, opts, &specs);
    }
    let rule = opts.rule;
    let cur = world.get_resource::<CurrentRide>();
    let w = cur.and_then(|c| c.world.as_ref()).ok_or(
        "no world package loaded: GPX routes are matched onto its roads (ride.switch --world PKG first)",
    )?;
    let net = w
        .net
        .as_ref()
        .ok_or("this world package has no road graph (format OCWPKG02 needed)")?;
    let params = ocw_world::matching::MatchParams::default().with_rule(rule);
    let mut report = setup::match_gpx_file(file, net, w.projection, &params)?;
    report.plan = report.plan.clone().with_ground(net);
    let route = ocw_world::GraphRoute::from_plan(&report.plan, net);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = catalog::route_file_name(dir, &route.name);
    std::fs::write(&path, route.to_text(Some((&w.name, net.fingerprint()))))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let spec = w.spec.clone();
    let mut out = format!("{}\nsaved as {}", report.summary(), path.display());
    if ride {
        let choice = RideChoice::World {
            world: spec,
            mode: WorldMode::Route(path.display().to_string()),
        };
        out.push('\n');
        out.push_str(&begin_switch(world, choice)?);
    } else {
        refresh_catalog(world);
    }
    Ok(out)
}

/// Saves a GPX imported on a grid into `dir` (spec 2.7 G6): the route as
/// `NAME.ocw-graph-route` with its origin lines, the stripped GPX beside
/// it as `NAME.source.gpx`. Returns the route file and the GPX's name.
pub fn save_grid_import(
    dir: &Path,
    got: &ocw_worldstore::stream::grid::gpx::GridGpxImport,
    trim_near_home: bool,
) -> Result<(PathBuf, String), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = catalog::route_file_name(dir, &got.import.name);
    let gpx_path = path.with_extension("source.gpx");
    let gpx_name = gpx_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    std::fs::write(&gpx_path, &got.import.kept_gpx)
        .map_err(|e| format!("{}: {e}", gpx_path.display()))?;
    std::fs::write(&path, got.route_file_text(&gpx_name, trim_near_home))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((path, gpx_name))
}

/// The grid side of [`import_gpx_with`]: matched onto the first of
/// `specs` that holds the track, saved as `NAME.ocw-graph-route` with
/// `NAME.source.gpx` (the stripped GPX) beside it.
fn import_gpx_on_grid(
    world: &mut World,
    file: &Path,
    dir: &Path,
    ride: bool,
    opts: &ocw_world::gpx_import::ImportOptions,
    specs: &[String],
) -> Result<String, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut opts = opts.clone();
    if opts.name.is_none() && ocw_world::gpx::Gpx::parse(&text).is_ok_and(|g| g.name.is_none()) {
        opts.name = file.file_stem().map(|s| s.to_string_lossy().into_owned());
    }
    let args = world.resource::<Args>().clone();
    let mut shown = 0usize;
    let (got, spec) =
        crate::world_stream::import_gpx_on_grids(&args, specs, &text, &opts, &mut |b| {
            if b.done == b.wanted.len() || b.done >= shown + 4 {
                shown = b.done;
                info!("{}", b.line());
            }
        })
        .map_err(|e| format!("{}: {e}", file.display()))?;
    let (path, gpx_name) = save_grid_import(dir, &got, opts.trim_near_home)?;
    let mut out = format!(
        "{}\nsaved as {} (the GPX kept beside it as {gpx_name})",
        got.summary(),
        path.display()
    );
    if ride {
        // The grid it was matched on (the one ridden now as it was given).
        let choice = RideChoice::World {
            world: spec,
            mode: WorldMode::Route(path.display().to_string()),
        };
        out.push('\n');
        out.push_str(&begin_switch(world, choice)?);
    } else {
        refresh_catalog(world);
    }
    Ok(out)
}

fn register_commands(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        choice::command(),
        |world, m| {
            let choice = RideChoice::from_switch(&SwitchArgs::from_matches(m))?;
            let done = begin_switch(world, choice);
            if let Err(e) = &done {
                // A menu row asked for it: never without a word.
                if ocw_ui::room::in_room(world) && world.resource::<Pending>().0.is_none() {
                    ocw_ui::room::failed(world, e.clone());
                } else {
                    ocw_ui::world_list::say(world, format!("This ride did not start: {e}"));
                }
            }
            done
        },
    ))
    // Tab completion (spec §2.9): the test routes and the loaded package's
    // routes; the worlds found.
    .console_values("ride.switch", "route", |world, _| {
        refresh_catalog(world);
        let c = &world.resource::<RideCatalog>().0;
        choice::TEST_ROUTES
            .iter()
            .map(|r| (*r).to_owned())
            .chain(c.world.iter().flat_map(|w| w.routes.iter().map(|r| r.name.clone())))
            .collect()
    })
    .console_values("ride.switch", "world", |world, _| {
        refresh_catalog(world);
        let c = &world.resource::<RideCatalog>().0;
        c.worlds.iter().map(|w| w.id.clone()).collect()
    })
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.restart")
            .about("Start the current ride again in the app (new session and start point; the ride so far is saved)"),
        |world, _| {
            // A shared ride: the server restarts it at its start place
            // (spec 6.1 *Restart on a server*), never a world switch.
            if on_shared_ride(world) {
                return restart_shared(world);
            }
            let choice = current_ride(world)?.choice.clone();
            begin_switch(world, choice)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.current").about("What is ridden now, as a ride.switch line"),
        |world, _| {
            let c = current_ride(world)?;
            Ok(format!("{}\n{}", c.choice.describe(), c.choice.to_line()))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.import-gpx")
            .about("Match a GPX file onto the roads of the world ridden (a package, or a streamed grid: only the map blocks it crosses) and save it as your route (Navi -> Routes)")
            .arg(
                Arg::new("file")
                    .required(true)
                    .value_parser(value_parser!(PathBuf)),
            )
            .arg(
                Arg::new("ride")
                    .long("ride")
                    .action(ArgAction::SetTrue)
                    .help("Ride it at once"),
            )
            .arg(
                Arg::new("offroad-min")
                    .long("offroad-min")
                    .value_parser(value_parser!(f64))
                    .help("Shortest stretch away from the roads that becomes an off-road part, m (default: route.offroad_min_m)"),
            )
            .arg(
                Arg::new("offroad-away")
                    .long("offroad-away")
                    .value_parser(value_parser!(f64))
                    .help("How far from every road such a stretch must be, m (default: route.offroad_away_m)"),
            )
            .arg(
                Arg::new("grid")
                    .long("grid")
                    .help("Match it onto this streamed world (the earth's root.json#LAT,LON, or a local build's root.json / grid.json with #ZONE; default: the one ridden now, else those kept here)"),
            )
            .arg(
                Arg::new("name")
                    .long("name")
                    .help("The route's name (default: the GPX track's)"),
            )
            .arg(
                Arg::new("no-trim")
                    .long("no-trim")
                    .action(ArgAction::SetTrue)
                    .help("Keep the ends near home (default: an end on a residential street loses up to 500 m)"),
            )
            .arg(
                Arg::new("gap")
                    .long("gap")
                    .help("A GPX that leaves the built world and comes back: ride-on (default: over the built roads), end (at the gap) or part N (only that part; spec 4.7.5 Q5)"),
            )
            .arg(
                Arg::new("into")
                    .long("into")
                    .value_parser(value_parser!(PathBuf))
                    .help("Save into this folder (default: your routes folder)"),
            ),
        |world, m| {
            let file = m.get_one::<PathBuf>("file").expect("required").clone();
            let dir = match m.get_one::<PathBuf>("into") {
                Some(d) => d.clone(),
                None => routes_dir().ok_or("no data directory for routes")?,
            };
            let set = import_rule(world);
            let rule = ocw_world::OffRoadRule::new(
                m.get_one::<f64>("offroad-min").copied().unwrap_or(set.min_m),
                m.get_one::<f64>("offroad-away").copied().unwrap_or(set.away_m),
            );
            let gap = match m.get_one::<String>("gap") {
                Some(g) => ocw_world::gpx_import::GapChoice::parse(g)
                    .ok_or_else(|| format!("--gap {g:?}: ride-on, end or part N"))?,
                None => ocw_world::gpx_import::GapChoice::RideOn,
            };
            let opts = ocw_world::gpx_import::ImportOptions {
                name: m.get_one::<String>("name").cloned(),
                rule,
                trim_near_home: !m.get_flag("no-trim"),
                gap,
            };
            let grid = m.get_one::<String>("grid").cloned();
            import_gpx_with(world, &file, &dir, m.get_flag("ride"), &opts, grid)
        },
    ));
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::{Duration, Instant};

    use clap::Parser;
    use ocw_render::console::ConsoleCorePlugin;
    use ocw_world::Route;

    use super::*;
    use ocw_worldstore::made_up_site::{CATALOGUE, Region, Site};

    /// The desktop's ride plugins without a window, on the test loop,
    /// recording into a temporary directory.
    fn app(name: &str) -> (App, PathBuf) {
        let rides = std::env::temp_dir().join(format!("ocw-ride-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&rides);
        let app = app_with(&rides, None);
        (app, rides)
    }

    /// [`app`] recording into `rides`; with `activities` the activities'
    /// plugin too, on that folder (a scratch OCW folder's).
    fn app_with(
        rides: &std::path::Path,
        activities: Option<crate::activities::ActivitiesFolder>,
    ) -> App {
        let args = Args::parse_from([
            "ocw-desktop",
            "--bots",
            "1",
            "--virtual",
            "--route",
            "loop",
            "--record",
            "true",
            // An empty world cache: the World list is the test routes only.
            "--world-cache",
            rides.join("no-cache").to_str().unwrap(),
        ]);
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(args.clone())
            .insert_resource(RideView::new(Route::test_loop()));
        insert_setup(app.world_mut(), setup::build(&args).unwrap());
        app.add_plugins((
            connection::ConnectionPlugin {
                route: Route::test_loop(),
            },
            crate::devices::DevicesPlugin,
            crate::recording::RecordingPlugin {
                dir: Some(rides.to_path_buf()),
            },
        ));
        if let Some(a) = activities {
            app.insert_resource(a)
                .add_plugins(crate::activities::ActivitiesPlugin);
        }
        app.add_plugins((crate::menu::MenuPlugin, RidePlugin));
        app.world_mut().resource_mut::<ConsoleState>().permission = Permission::Dev;
        app.update();
        app
    }

    fn run(app: &mut App, line: &str) -> String {
        app.world_mut().resource_mut::<ConsoleState>().queue(line);
        app.update();
        app.world().resource::<ConsoleState>().log().join("\n")
    }

    fn update_until(app: &mut App, done: impl Fn(&World) -> bool) -> bool {
        // Returns as soon as it is done; the limit only ends a real hang. (10 s
        // were too short for two streaming joins on a busy Windows machine.)
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(60) {
            app.update();
            if done(app.world()) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    fn client(w: &World) -> &crate::client::ClientCore {
        &w.resource::<ClientState>().0
    }

    /// Restart on a server (spec 6.1 *Restart on a server*): on a shared
    /// ride R / `ride.restart` asks the server (here the app's own server,
    /// standing in for a remote one: it speaks the same protocol) – no
    /// world switch, no new session –; when the server has restarted the
    /// ride, the ride so far is saved as a FIT file and a new recording and
    /// ride time start, the session and its devices stay.
    #[test]
    fn a_restart_on_a_shared_ride_asks_the_server_and_starts_a_new_recording() {
        let (mut app, rides) = app("server-restart");
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        let own = client(app.world()).rider_id().unwrap();
        {
            let mut rec = app.world_mut().resource_mut::<Recording>();
            let track = Route::test_loop();
            // 130 s at 8 m/s: over 1 km, kept (spec 3.2.4a).
            for t in 0..130 {
                rec.recorder.observe(
                    &track,
                    None,
                    crate::recording::Sample {
                        game_s: f64::from(t),
                        distance: f64::from(t) * 8.0,
                        speed: 8.0,
                        power_w: 200.0,
                        ..Default::default()
                    },
                    1_700_000_000,
                );
            }
        }
        // As joined to a server.
        app.world_mut().resource_mut::<Args>().server = Some("127.0.0.1:47800".into());
        assert!(on_shared_ride(app.world()));
        let before = app.world().resource::<connection::SessionStart>().0;
        std::thread::sleep(Duration::from_millis(20));
        let log = run(&mut app, "ride.restart");
        assert!(log.contains("restarting at the start"), "{log}");
        assert!(update_until(&mut app, |w| w
            .resource::<ConsoleState>()
            .log()
            .iter()
            .any(|l| l == "ride restarted at the start: a new recording")));
        let w = app.world();
        assert!(
            w.resource::<ConsoleState>()
                .log()
                .iter()
                .any(|l| l.contains("ride restarted at the start") && !l.contains("recording")),
            "the server's answer"
        );
        // The same session (no switch), the ride time from now on.
        assert_eq!(client(w).rider_id(), Some(own));
        assert!(!w.resource::<CurrentRide>().switched);
        assert!(w.resource::<connection::SessionStart>().0 > before);
        // The ride so far saved, a new recording.
        assert_eq!(crate::strava::sync::ride_files(&rides).len(), 1);
        let _ = std::fs::remove_dir_all(&rides);
    }

    #[test]
    fn switching_starts_a_new_session_and_keeps_the_devices() {
        let (mut app, rides) = app("switch");
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()
            && w.resource::<RideView>().riders.len() == 2));
        assert_eq!(
            client(app.world()).route().name(),
            Route::test_loop().name()
        );
        let samples = client(app.world()).stats().samples_out;
        // A minute and more of riding: the recording is saved on the switch.
        {
            let mut rec = app.world_mut().resource_mut::<Recording>();
            let track = Route::test_loop();
            // 130 s at 8 m/s: over 1 km, kept (spec 3.2.4a).
            for t in 0..130 {
                rec.recorder.observe(
                    &track,
                    None,
                    crate::recording::Sample {
                        game_s: f64::from(t),
                        distance: f64::from(t) * 8.0,
                        speed: 8.0,
                        power_w: 200.0,
                        ..Default::default()
                    },
                    1_700_000_000,
                );
            }
        }
        // A running event ends with the switch.
        run(&mut app, "event race --bots 2 --km 0.5");
        assert!(update_until(&mut app, |w| client(w).event_info().is_some()));
        let log = run(&mut app, "ride.switch --route hills");
        assert!(log.contains("loading test route hills"), "{log}");
        assert!(update_until(&mut app, |w| w
            .resource::<Loading>()
            .0
            .is_none()));
        let w = app.world();
        assert!(
            w.resource::<ConsoleState>()
                .log()
                .iter()
                .any(|l| l == "riding test route hills")
        );
        // The new course: route, view, options, current ride.
        assert_eq!(client(w).route().name(), Route::test_hills().name());
        assert_eq!(
            w.resource::<RideView>().route.name(),
            Route::test_hills().name()
        );
        assert_eq!(w.resource::<Args>().route.as_deref(), Some("hills"));
        assert!(w.resource::<CurrentRide>().switched);
        assert_eq!(
            w.resource::<CurrentRide>().choice,
            RideChoice::TestRoute("hills".into())
        );
        // The old ride was saved; the new recording is empty.
        let saved = crate::strava::sync::ride_files(&rides);
        assert_eq!(saved.len(), 1, "{saved:?}");
        assert_eq!(
            crate::recording::load_meta(&rides.join(&saved[0]))
                .unwrap()
                .route,
            Route::test_loop().name()
        );
        assert!(w.resource::<Recording>().recorder.records().len() <= 1);
        // The new session: joined again, its bot appears, the ride time
        // starts again, the virtual trainer's samples still arrive.
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()
            && w.resource::<RideView>().riders.len() == 2));
        assert!(app.world().resource::<RideView>().elapsed_s < 5.0);
        let n0 = client(app.world()).stats().samples_out;
        assert!(update_until(&mut app, |w| client(w).stats().samples_out > n0 + 2));
        let _ = samples;
        assert!(
            app.world()
                .resource::<RideView>()
                .status
                .contains("trainer SIM"),
            "the trainer stays"
        );
        assert!(client(app.world()).event_info().is_none());
        assert!(app.world().resource::<RideView>().event.is_none());
        // The ride switch is scriptable; R now restarts this ride in the app.
        assert!(run(&mut app, "ride.current").contains("ride.switch --route hills"));
    }

    /// Settings with these values (the rest default).
    fn settings_with(values: &[(&str, &str)]) -> ocw_ui::settings::UserSettings {
        let mut settings = ocw_ui::settings::UserSettings::default();
        for (k, v) in values {
            settings.settings.set(k, v).unwrap();
        }
        settings
    }

    fn join_state(w: &World) -> ocw_client::join::JoinState {
        w.resource::<ocw_ui::join::JoinUi>().info.flow.state.clone()
    }

    /// Ride → Join (spec §3.2.1): a wrong fingerprint keeps the ride; the
    /// right link switches to the server at runtime (its bots appear, the
    /// options say where); Leave rides on alone on the same route.
    #[test]
    fn joins_a_shared_ride_at_runtime_and_leaves() {
        use ocw_client::join::{JoinFailure, JoinState};
        let (mut app, _) = app("join");
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()
            && w.resource::<RideView>().riders.len() == 2));
        let (addr, fp, stop, thread) = crate::connection::tests::remote_server(3);
        let port = addr.port();
        // A certificate that is not the link's: refused, the ride goes on.
        let log = run(
            &mut app,
            &format!("join ocw://127.0.0.1:{port}?cert={}", "00".repeat(32)),
        );
        assert!(log.contains("connecting to 127.0.0.1"), "{log}");
        assert!(update_until(&mut app, |w| matches!(
            join_state(w),
            JoinState::Failed { .. }
        )));
        assert!(
            matches!(
                join_state(app.world()),
                JoinState::Failed {
                    why: JoinFailure::Certificate(_),
                    ..
                }
            ),
            "{:?}",
            join_state(app.world())
        );
        assert!(app.world().resource::<Args>().server.is_none());
        assert!(client(app.world()).rider_id().is_some(), "still riding");
        // The right link: the server's route is loaded, then the switch.
        run(
            &mut app,
            &format!("join ocw://127.0.0.1:{port}?cert={fp}&name=Test%20Ride"),
        );
        assert!(update_until(&mut app, |w| matches!(
            join_state(w),
            JoinState::Joined { .. }
        ) && client(w)
            .rider_id()
            .is_some()
            && w.resource::<RideView>().riders.len() == 4));
        let w = app.world();
        assert_eq!(
            w.resource::<Args>().server.as_deref(),
            Some(format!("127.0.0.1:{port}").as_str())
        );
        assert_eq!(
            w.resource::<ocw_ui::menu::MenuRideMode>().0,
            ocw_client::menu::model::RideMode::Joined
        );
        let recent = &w.resource::<ocw_ui::join::JoinUi>().info.recent;
        assert_eq!(recent.entries.len(), 1);
        assert!(
            recent.entries[0].label().starts_with("Test Ride – route"),
            "{:?}",
            recent
        );
        assert_eq!(
            w.resource::<ConsoleState>().permission,
            Permission::User,
            "no dev commands on a shared server"
        );
        // Leave: the local server again, its one bot.
        let log = run(&mut app, "leave");
        assert!(log.contains("riding on alone"), "{log}");
        assert!(app.world().resource::<Args>().server.is_none());
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()
            && w.resource::<RideView>().riders.len() == 2));
        assert_eq!(join_state(app.world()), JoinState::Idle);
        assert_eq!(
            client(app.world()).route().name(),
            Route::test_loop().name()
        );
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        thread.join().unwrap();
        // Not in a shared ride: nothing to leave.
        assert!(run(&mut app, "leave").contains("not in a shared ride"));
    }

    /// Riding with others at a picked place on the desktop (spec 3.2.1,
    /// 11.4.3 T4): `room.join` – the row's line – joins the public
    /// server's room with the place in the hello; a room the server refuses
    /// brings the menu back at the place with the reason and the ride
    /// alone, the ride going on.
    #[test]
    fn a_pick_near_a_room_joins_it_or_says_why_not() {
        use ocw_client::join::JoinState;
        use ocw_client::menu::rooms::{ALONE, WITH_OTHERS};
        let (mut app, _) = app("join-room");
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        app.insert_resource(ocw_ui::world_list::memory_source(
            CATALOGUE,
            streamed_site_bf(),
            streamed::open_for_tests,
        ));
        run(&mut app, "world.list-refresh");
        app.update();
        let (addr, fp, stop, thread) = crate::connection::tests::remote_server(1);
        let info = format!(
            r#"{{"join": "ocw://127.0.0.1:{}?cert={fp}", "riders": 1, "any_start": true}}"#,
            addr.port()
        );
        let i = info.clone();
        app.insert_resource(public::PublicFetcher(std::sync::Arc::new(
            move |_: &str| Ok(i.clone()),
        )));
        app.world_mut()
            .resource_mut::<ocw_ui::rooms::RoomsSource>()
            .fetch = std::sync::Arc::new(move |_, inbox| {
            *inbox.lock().unwrap() = Some(Ok((200, info.clone())));
        });
        let frame = ocw_world::geo::UtmFrame {
            zone: ocw_world::geo::UtmZone::parse("32N").unwrap(),
            easting0: 454_000.0,
            northing0: 5_414_000.0,
        };
        let (lat, lon) = frame.unproject([-1250.0, 3400.0]);
        // A room this server does not run.
        run(&mut app, &format!("room.join gone {lat} {lon}"));
        let rooms = |w: &World| {
            w.resource::<ocw_ui::world_list::StreamedWorldsMenu>()
                .0
                .rooms
                .clone()
        };
        assert!(update_until(&mut app, |w| rooms(w).failed.is_some()));
        let why = rooms(app.world()).failed.unwrap().why;
        assert!(why.contains("gone"), "{why}");
        assert!(client(app.world()).rider_id().is_some(), "still riding");
        assert!(app.world().resource::<Args>().server.is_none());
        for _ in 0..4 {
            app.update();
        }
        let items = app
            .world()
            .resource::<ocw_render::menu::MenuView>()
            .items
            .clone();
        assert!(
            items.iter().any(|i| i.starts_with(WITH_OTHERS)),
            "{items:?}"
        );
        assert!(items.iter().any(|i| i.starts_with(ALONE)), "{items:?}");
        // The server's own room.
        run(&mut app, &format!("room.join main {lat} {lon}"));
        assert!(
            update_until(&mut app, |w| matches!(
                join_state(w),
                JoinState::Joined { .. }
            )),
            "{:?}",
            join_state(app.world())
        );
        let start = crate::reconnect::link(app.world())
            .and_then(|l| l.start)
            .expect("the place in the hello")
            .lat_lon();
        assert!((start.0 - lat).abs() < 1e-4 && (start.1 - lon).abs() < 1e-4);
        assert!(rooms(app.world()).failed.is_none());
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        thread.join().unwrap();
    }

    /// `join public` (spec 11.5): the Join page offers the public server
    /// first, its join info (a fake fetcher here – no test touches the
    /// network) leads to its link and the ride switches to it; a server
    /// whose world is not installed is said before any connection.
    #[test]
    fn joins_the_public_server_by_its_join_info() {
        use ocw_client::join::JoinState;
        use ocw_client::menu::join::PublicState;
        let (mut app, _) = app("join-public");
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        let public_of = |w: &World| w.resource::<ocw_ui::join::JoinUi>().info.public.clone();
        // The default: the built-in public server.
        assert_eq!(
            public_of(app.world()).map(|p| p.url),
            Some(ocw_client::public::PUBLIC_JOIN_INFO.to_owned())
        );
        // A server riding a world that is not here: no connection.
        let fetched = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let f = fetched.clone();
        app.insert_resource(public::PublicFetcher(std::sync::Arc::new(move |url: &str| {
            f.lock().unwrap().push(url.to_owned());
            Ok(format!(
                r#"{{"join": "ocw://127.0.0.1:9?cert={}&world=fictional-valley@3", "world": "fictional-valley", "world_version": 3}}"#,
                "ab".repeat(32)
            ))
        })));
        let log = run(&mut app, "join public");
        assert!(
            log.contains("finding the public server (ocw.newk.it)"),
            "{log}"
        );
        assert!(update_until(&mut app, |w| matches!(
            public_of(w).map(|p| p.state),
            Some(PublicState::Missing { .. })
        )));
        assert_eq!(
            join_state(app.world()),
            JoinState::Idle,
            "nothing connected"
        );
        let log = app.world().resource::<ConsoleState>().log().join("\n");
        assert!(
            log.contains("fictional-valley@3, which is not installed here"),
            "{log}"
        );
        assert_eq!(
            fetched.lock().unwrap()[0],
            ocw_client::public::PUBLIC_JOIN_INFO
        );
        // A server on a test route: joined through its link.
        let (addr, fp, stop, thread) = crate::connection::tests::remote_server(1);
        let port = addr.port();
        app.insert_resource(public::PublicFetcher(std::sync::Arc::new(move |_: &str| {
            Ok(format!(
                r#"{{"join": "ocw://127.0.0.1:{port}?cert={fp}", "voice": "wss://voice.example.org"}}"#
            ))
        })));
        run(&mut app, "join public");
        assert!(update_until(&mut app, |w| matches!(
            join_state(w),
            JoinState::Joined { .. }
        )));
        assert_eq!(
            app.world().resource::<Args>().server.as_deref(),
            Some(format!("127.0.0.1:{port}").as_str())
        );
        assert_eq!(
            public_of(app.world()).map(|p| p.state),
            Some(PublicState::Idle)
        );
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        thread.join().unwrap();
    }

    /// The deploy server's join info names no download and the files site
    /// has no world catalogue (2026-12-06: a desktop without the server's
    /// world could not join the public server – "the server names no
    /// download for it"): the page offers the world from the public mirror
    /// by its id and version, refuses another build before a package byte,
    /// downloads the server's build (signature and hashes checked) and
    /// joins (spec 4.7.1 *Download on join*, 11.6).
    #[test]
    fn downloads_the_public_servers_world_from_the_mirror_and_joins() {
        use ocw_client::join::JoinState;
        use ocw_client::menu::join::PublicState;
        use ocw_world::manifest::{
            Attribution, Manifest, RootKeyPair, SignedManifest, SigningKeyPair,
        };
        let (mut app, rides) = app("join-public-mirror");
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        // The download on join (worlds.streaming off; on is the stream
        // join's test below).
        app.insert_resource(settings_with(&[(ocw_client::public::STREAMING, "off")]));
        let public_of = |w: &World| {
            w.resource::<ocw_ui::join::JoinUi>()
                .info
                .public
                .clone()
                .map(|p| p.state)
        };
        // The mirror: a package and its signed manifest in the publish
        // layout (`<id>/<version>/manifest.json`), signed under a root this
        // app trusts (`--trust-root`); no catalogue on the files site.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let root = RootKeyPair::from_seed("Mirror test root", [21; 32]);
        let cert = root.certify(
            "mirror test key",
            SigningKeyPair::public_key_of([22; 32]),
            now - 3600,
            now + 86_400,
        );
        let key = SigningKeyPair::new([22; 32], cert).unwrap();
        std::fs::create_dir_all(&rides).unwrap();
        let root_file = rides.join("mirror-root.pub.json");
        std::fs::write(&root_file, root.public().to_json()).unwrap();
        app.world_mut()
            .resource_mut::<Args>()
            .trust_root
            .push(root_file);
        let pkg: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let sha = ocw_world::manifest::sha256(&pkg).to_string();
        let mut m = Manifest::new(
            "fiction/valley",
            "Fictional Valley",
            3,
            now - 60,
            "test",
            vec![Attribution::openstreetmap()],
        )
        .unwrap();
        m.add_file("valley.ocwpkg", &pkg).unwrap();
        let site = ocw_worldstore::serve::RangeServer::memory([
            (
                "mirror/fiction/valley/3/manifest.json".to_string(),
                SignedManifest::signed(&m, &key).to_json().into_bytes(),
            ),
            (
                "mirror/fiction/valley/3/valley.ocwpkg".to_string(),
                pkg.clone(),
            ),
        ]);
        app.insert_resource(public::WorldSites {
            catalogue_url: format!("{}/worlds/catalogue.json", site.url()),
            mirror_url: format!("{}/mirror/", site.url()),
        });
        let (addr, fp, stop, thread) = crate::connection::tests::remote_server(1);
        let port = addr.port();
        // As the deploy server serves it: no world_manifest.
        let link_fp = fp.clone();
        let info = move |sha: &str| {
            let fp = &link_fp;
            format!(
                r#"{{"join": "ocw://127.0.0.1:{port}?cert={fp}&world=fiction/valley@3",
                    "world": "fiction/valley", "world_version": 3, "world_sha256": "{sha}"}}"#
            )
        };
        let served = std::sync::Arc::new(std::sync::Mutex::new(info(&"cd".repeat(32))));
        let s = served.clone();
        app.insert_resource(public::PublicFetcher(std::sync::Arc::new(
            move |_: &str| Ok(s.lock().unwrap().clone()),
        )));
        let pkg_requests = || {
            site.log()
                .iter()
                .filter(|l| l.path.ends_with(".ocwpkg"))
                .count()
        };
        // Another build than the server's on the mirror: not offered, no
        // package byte, nothing joined.
        run(&mut app, "join public");
        assert!(update_until(&mut app, |w| matches!(
            public_of(w),
            Some(PublicState::Missing { .. } | PublicState::Failed(_))
        )));
        assert_eq!(pkg_requests(), 0);
        assert_eq!(join_state(app.world()), JoinState::Idle);
        // The server's build: downloaded by itself (under 250 MB), joined.
        *served.lock().unwrap() = info(&sha);
        run(&mut app, "join public");
        assert!(
            update_until(&mut app, |w| matches!(
                join_state(w),
                JoinState::Joined { .. }
            )),
            "{:?} {:?}",
            public_of(app.world()),
            join_state(app.world())
        );
        assert_eq!(pkg_requests(), 1);
        let cache = ocw_worldstore::WorldCache::new(rides.join("no-cache"));
        assert!(cache.resolve("fiction/valley@3").is_some());
        assert_eq!(
            app.world().resource::<Args>().server.as_deref(),
            Some(format!("127.0.0.1:{port}").as_str())
        );
        // A world over worlds.ask_above_mb (here 0: always ask): the page
        // offers the mirror's copy (*Download the world and join*).
        run(&mut app, "leave");
        let mut m3 = Manifest::new(
            "fiction/ridge",
            "Fictional Ridge",
            5,
            now - 60,
            "test",
            vec![Attribution::openstreetmap()],
        )
        .unwrap();
        m3.add_file("ridge.ocwpkg", &pkg).unwrap();
        site.put(
            "mirror/fiction/ridge/5/manifest.json",
            SignedManifest::signed(&m3, &key).to_json().into_bytes(),
        );
        site.put("mirror/fiction/ridge/5/ridge.ocwpkg", pkg.clone());
        // worlds.ask_above_mb 0: always ask.
        app.insert_resource(settings_with(&[
            (ocw_client::public::ASK_ABOVE_MB, "0"),
            (ocw_client::public::STREAMING, "off"),
        ]));
        *served.lock().unwrap() = format!(
            r#"{{"join": "ocw://127.0.0.1:{port}?cert={fp}&world=fiction/ridge@5",
                "world": "fiction/ridge", "world_version": 5, "world_sha256": "{sha}"}}"#
        );
        let log = run(&mut app, "join public");
        assert!(
            update_until(&mut app, |w| matches!(
                public_of(w),
                Some(PublicState::Missing {
                    download: Some(_),
                    ..
                })
            )),
            "{log} {:?} {:?}",
            public_of(app.world()),
            join_state(app.world())
        );
        let Some(PublicState::Missing { download, why, .. }) = public_of(app.world()) else {
            unreachable!()
        };
        assert!(
            download
                .as_deref()
                .is_some_and(|d| d.ends_with("/mirror/fiction/ridge/5/manifest.json")),
            "{download:?}"
        );
        assert!(why.contains("download it to join?"), "{why}");
        let rows = ocw_client::menu::join::rows(
            ocw_client::menu::pages::Page::Join,
            &app.world().resource::<ocw_ui::join::JoinUi>().info,
        );
        assert!(
            rows.iter()
                .any(|r| r.label == "Download the world and join"),
            "{rows:?}"
        );
        assert_eq!(pkg_requests(), 1, "nothing of it fetched before the answer");
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        thread.join().unwrap();
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// The server's world is not installed here: said plainly, the ride
    /// goes on.
    #[test]
    fn a_missing_world_is_said_plainly() {
        let (mut app, _) = app("join-missing");
        let course = ocw_client::join::ServerCourse {
            world: Some(("Fictional Valley".into(), 7)),
            free_ride: true,
            graph_route: String::new(),
            route_id: String::new(),
            ..Default::default()
        };
        // A probe as `join` makes it, with a link naming a manifest URL.
        let link = ocw_protocol::join::JoinLink::parse(
            "ocw://localhost?world=https://worlds.example.org/valley/manifest.json",
        )
        .unwrap();
        // worlds.streaming on (the default, spec 4.7.4 Q4 (a)): the link's
        // manifest is streamed.
        assert_eq!(
            join::course_choice_for(app.world_mut(), &link, &course).unwrap(),
            RideChoice::World {
                world: "https://worlds.example.org/valley/manifest.json".into(),
                mode: choice::WorldMode::FreeRide { start: None },
            }
        );
        // Off: said plainly, with the download.
        app.insert_resource(settings_with(&[(ocw_client::public::STREAMING, "off")]));
        let why = join::course_choice_for(app.world_mut(), &link, &course).unwrap_err();
        let m = why.message();
        assert!(
            m.contains("Fictional Valley") && m.contains("not installed"),
            "{m}"
        );
        assert!(
            m.contains("--fetch-world https://worlds.example.org/valley/manifest.json"),
            "{m}"
        );
        // A test route is found by its id.
        let course = ocw_client::join::ServerCourse {
            world: None,
            free_ride: false,
            graph_route: String::new(),
            route_id: Route::test_hills().id().to_owned(),
            ..Default::default()
        };
        assert_eq!(
            join::course_choice_for(app.world_mut(), &link, &course).unwrap(),
            RideChoice::TestRoute("hills".into())
        );
    }

    /// A game server riding Streamtown free (spec 6.1), its start the
    /// desktop's fixed one (`random_start(1)`).
    fn streamtown_server(
        net: std::sync::Arc<ocw_world::RoadNetwork>,
    ) -> (
        std::net::SocketAddr,
        String,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        std::thread::JoinHandle<()>,
    ) {
        world_server(net, None)
    }

    /// [`streamtown_server`] on `net`, naming the grid version `grid` in
    /// its `Welcome` (spec 4.7.4 S-3c) when it rides one.
    fn world_server(
        net: std::sync::Arc<ocw_world::RoadNetwork>,
        grid: Option<ocw_protocol::v1::WorldGridId>,
    ) -> (
        std::net::SocketAddr,
        String,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        std::thread::JoinHandle<()>,
    ) {
        use ocw_server::net::{NetServer, ServerIdentity};
        use std::sync::atomic::{AtomicBool, Ordering};
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let (edge, offset_m, forward) = net.random_start(1).unwrap();
        let thread = std::thread::spawn(move || {
            let id = ServerIdentity::self_signed().unwrap();
            let mut server = NetServer::bind("127.0.0.1:0".parse().unwrap(), &id).unwrap();
            tx.send((server.local_addr(), server.fingerprint().to_owned()))
                .unwrap();
            let mut game = ocw_server::GameServer::new(
                ocw_server::Course::FreeRide {
                    net,
                    start: ocw_sim::FreeRideStart {
                        edge,
                        offset_m,
                        forward,
                    },
                },
                ocw_server::ServerConfig::default(),
            );
            game.set_world_grid(grid);
            while !s.load(Ordering::SeqCst) {
                server.pump(&mut game);
                let out = game.tick();
                server.broadcast(&game, &out);
                std::thread::sleep(Duration::from_millis(20));
            }
            server.shutdown();
        });
        let (addr, fp) = rx.recv_timeout(Duration::from_secs(60)).unwrap();
        (addr, fp, stop, thread)
    }

    /// Stream on join (spec 4.7.4 Q4 (a), at the app's layer): the public
    /// server rides Streamtown, which is not installed (an empty world
    /// cache), and its join info names the world's manifest
    /// (`ocw-server --world-manifest-url`) on a local files site. With
    /// `worlds.streaming` on (the default) the join streams it – the ride
    /// starts with the corridor of its first 5 km in the cache and far
    /// less than the package fetched, nothing installed –; with it off the
    /// join downloads the whole package first, as before.
    #[test]
    fn joins_the_public_server_streaming_its_world() {
        use ocw_client::join::JoinState;
        use ocw_world::manifest::{
            Attribution, Manifest, RootKeyPair, SignedManifest, SigningKeyPair,
        };
        let (mut app, rides) = app("join-stream");
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let root = RootKeyPair::from_seed("Stream join test root", [31; 32]);
        let cert = root.certify(
            "stream join test key",
            SigningKeyPair::public_key_of([32; 32]),
            now - 3600,
            now + 86_400,
        );
        let key = SigningKeyPair::new([32; 32], cert).unwrap();
        std::fs::create_dir_all(&rides).unwrap();
        let root_file = rides.join("stream-root.pub.json");
        std::fs::write(&root_file, root.public().to_json()).unwrap();
        {
            let mut args = app.world_mut().resource_mut::<Args>();
            args.trust_root.push(root_file);
            // The desktop's fixed free-ride start, as the server's.
            args.random_start = Some(false);
        }
        let full = crate::world_stream::tests::package();
        let pkg = full.to_bytes();
        let sha = ocw_world::manifest::sha256(&pkg).to_string();
        let mut m = Manifest::new(
            "test/streamtown",
            "Streamtown",
            1,
            now - 60,
            "test",
            vec![Attribution::openstreetmap()],
        )
        .unwrap();
        m.add_file("streamtown.ocwpkg", &pkg).unwrap();
        let site = ocw_worldstore::serve::RangeServer::memory([
            (
                "w/test/streamtown/1/manifest.json".to_string(),
                SignedManifest::signed(&m, &key).to_json().into_bytes(),
            ),
            (
                "w/test/streamtown/1/streamtown.ocwpkg".to_string(),
                pkg.clone(),
            ),
        ]);
        // No catalogue, no mirror: only the join info names the world.
        app.insert_resource(public::WorldSites {
            catalogue_url: format!("{}/none/catalogue.json", site.url()),
            mirror_url: String::new(),
        });
        let net = std::sync::Arc::new(
            ocw_world::RoadNetwork::new(full.graph.clone().unwrap())
                .with_package_name("Streamtown"),
        );
        let (addr, fp, stop, thread) = streamtown_server(net.clone());
        let port = addr.port();
        let manifest = format!("{}/w/test/streamtown/1/manifest.json", site.url());
        let info = format!(
            r#"{{"join": "ocw://127.0.0.1:{port}?cert={fp}&world=test/streamtown@1",
                "world": "test/streamtown", "world_version": 1, "world_sha256": "{sha}",
                "world_manifest": "{manifest}"}}"#
        );
        app.insert_resource(public::PublicFetcher(std::sync::Arc::new(
            move |_: &str| Ok(info.clone()),
        )));
        let pkg_bytes = || {
            site.log()
                .iter()
                .filter(|l| l.path.ends_with(".ocwpkg"))
                .map(|l| l.bytes)
                .sum::<u64>()
        };
        // Streaming on (the default): joined on the streamed world.
        run(&mut app, "join public");
        assert!(
            update_until(&mut app, |w| matches!(
                join_state(w),
                JoinState::Joined { .. }
            )),
            "{:?} {}",
            join_state(app.world()),
            app.world().resource::<ConsoleState>().log().join("\n")
        );
        assert_eq!(
            app.world().resource::<Args>().world.as_deref(),
            Some(manifest.as_str()),
            "the ride's world is the manifest URL"
        );
        assert!(app.world().resource::<Args>().free_ride);
        let streamed = pkg_bytes();
        {
            let stream = app.world().resource::<crate::world_stream::DesktopStream>();
            assert!(stream.remote.is_some(), "streamed from the files site");
            // The corridor of the first 5 km ahead of the start (to the
            // road's end) was in place before the ride began.
            let (edge, offset_m, forward) = net.random_start(1).unwrap();
            let e = net.edge(edge);
            let x0 = e.points[0][0] + offset_m;
            let ahead_end = if forward {
                (x0 + 5000.0).min(15_900.0)
            } else {
                (x0 - 5000.0).max(100.0)
            };
            let (lo, hi) = (x0.min(ahead_end), x0.max(ahead_end));
            let mut x = lo;
            while x <= hi {
                let key = ocw_world::package::TileKey {
                    x: (x / 1000.0).floor() as i32,
                    z: 0,
                };
                assert!(
                    stream.resident.is_resident(key),
                    "{key:?} of the first 5 km"
                );
                x += 250.0;
            }
            assert!(
                stream.resident.len() < full.tiles.len(),
                "not the whole world: {}",
                stream.status_line()
            );
            println!(
                "stream join: {} package bytes of {}; {}",
                streamed,
                pkg.len(),
                stream.status_line()
            );
        }
        // Streamed by range requests only, never the whole file (the tiny
        // test package's bytes are no measure: its chunks are smaller
        // than the requests' overlap).
        let pkg_requests: Vec<_> = site
            .log()
            .into_iter()
            .filter(|l| l.path.ends_with(".ocwpkg"))
            .collect();
        assert!(streamed > 0 && !pkg_requests.is_empty());
        assert!(
            pkg_requests.iter().all(|l| l.range.is_some()),
            "{pkg_requests:?}"
        );
        // Nothing installed: the stream's cache only.
        let cache = ocw_worldstore::WorldCache::new(rides.join("no-cache"));
        assert!(cache.resolve("test/streamtown@1").is_none());
        // Streaming off: today's download of the whole package, then the
        // join on the installed copy.
        run(&mut app, "leave");
        app.insert_resource(settings_with(&[(ocw_client::public::STREAMING, "off")]));
        run(&mut app, "join public");
        assert!(
            update_until(&mut app, |w| matches!(
                join_state(w),
                JoinState::Joined { .. }
            ) && w
                .resource::<Args>()
                .world
                .as_deref()
                .is_some_and(|w| !w.starts_with("http"))),
            "{:?} {}",
            join_state(app.world()),
            app.world().resource::<ConsoleState>().log().join("\n")
        );
        assert!(
            cache.resolve("test/streamtown@1").is_some(),
            "downloaded whole"
        );
        assert!(
            pkg_bytes() - streamed >= pkg.len() as u64,
            "the whole package: {} of {}",
            pkg_bytes() - streamed,
            pkg.len()
        );
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        thread.join().unwrap();
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// A made-up signed grid version on a local files site
    /// (`/worlds/grid/<version>/…`): Streamtown as a zone of UTM 32N with
    /// the route "Long Road Out" in its graph blocks, its root key trusted
    /// by `app`. The site, the version's root URL with its zone and the
    /// root's SHA-256.
    pub(crate) fn grid_site(
        app: &mut App,
        rides: &std::path::Path,
        version: &str,
    ) -> (
        ocw_worldstore::serve::RangeServer,
        String,
        ocw_world::manifest::Sha256Hash,
    ) {
        use ocw_world::graph::EdgeId;
        use ocw_world::graph_route::{GraphRoute, RouteStep};
        use ocw_world::grid::{files, root};
        use ocw_world::manifest::{RootKeyPair, SigningKeyPair};
        let now = ocw_worldstore::now_unix_s();
        let root_key = RootKeyPair::from_seed("Grid host test root", [51; 32]);
        let cert = root_key.certify(
            "grid host test key",
            SigningKeyPair::public_key_of([52; 32]),
            now - 3600,
            now + 86_400,
        );
        let key = SigningKeyPair::new([52; 32], cert).unwrap();
        std::fs::create_dir_all(rides).unwrap();
        let root_file = rides.join("grid-host-root.pub.json");
        std::fs::write(&root_file, root_key.public().to_json()).unwrap();
        {
            let mut args = app.world_mut().resource_mut::<Args>();
            args.trust_root.push(root_file);
            args.random_start = Some(false);
        }
        let mut pkg = crate::world_stream::tests::package();
        pkg.routes = vec![GraphRoute {
            name: "Long Road Out".into(),
            steps: vec![RouteStep::Edge {
                id: EdgeId(1),
                from_m: 0.0,
                to_m: 1500.0,
            }],
            is_loop: false,
            off_road: Default::default(),
        }];
        pkg.set_projection(ocw_world::geo::Projection::Utm(ocw_world::geo::UtmFrame {
            zone: ocw_world::geo::UtmZone::new(32, false).unwrap(),
            easting0: 766_000.0,
            northing0: 5_232_000.0,
        }));
        let pkg = ocw_world::WorldPackage::from_bytes(&pkg.to_bytes()).unwrap();
        let (zone, grid_files) = files::grid_files(&pkg).unwrap();
        let index = files::GridIndex {
            format: files::INDEX_FORMAT,
            version: version.into(),
            source: pkg.name.clone(),
            zones: vec![zone],
        };
        let built = root::build(Some(&index), None, version, now - 60).unwrap();
        let root_json = root::to_signed_json(&built.root, &key);
        let root_sha = ocw_world::manifest::sha256(root_json.as_bytes());
        let mut site_files: Vec<(String, Vec<u8>)> = grid_files
            .iter()
            .chain(built.files.iter())
            .map(|(p, b)| (format!("worlds/grid/{version}/{p}"), b.clone()))
            .collect();
        site_files.push((
            format!("worlds/grid/{version}/{}", root::ROOT_FILE),
            root_json.into_bytes(),
        ));
        site_files.push((
            format!("worlds/grid/{}", root::LATEST_FILE),
            format!("{version}\n").into_bytes(),
        ));
        let site = ocw_worldstore::serve::RangeServer::memory(site_files);
        let url = format!("{}/worlds/grid/{version}/root.json#32N", site.url());
        (site, url, root_sha)
    }

    /// Ride → Host a ride on a streamed grid world (spec 4.7.4; the user,
    /// 2026-12-14: "make sure the host a ride sees the streaming worlds and
    /// routes, not the packages"), at the app layer: a ride opens a made-up
    /// signed grid from its files site – the app keeps it with the routes
    /// its blocks carry; after a switch to a test route the wizard's world
    /// page lists that grid and the test routes (no package), its route
    /// page the grid's route; *Start hosting* rides the grid's version on
    /// the app's server, whose Welcome names the version and root, and the
    /// join link names the grid.
    /// The world-switch leak (spec 11.4.2 S9 *World switch frees the old
    /// world*; 8.6 GB RSS after a switch and back, v8.27), at the app
    /// layer: the desktop rides a made-up signed grid, rides it again
    /// (`ride.restart`: a new load) and switches to a test route – each
    /// time the world ridden before is freed: its world set, home package
    /// and road network (held by the render, the stream, the client and
    /// the old session's server thread). Five round trips leave one world.
    #[test]
    fn a_world_switch_frees_the_old_world() {
        use std::sync::{Arc, Weak};
        let (mut app, rides) = app("leak-switch");
        app.add_plugins(ocw_render::memory::MemoryPlugin);
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        let (_site, grid_url, _) = grid_site(&mut app, &rides, "fictional-leak");
        let log_of = |app: &App| app.world().resource::<ConsoleState>().log().join("\n");
        // The world ridden now, as weak links.
        type Held = (
            Weak<ocw_world::WorldSet>,
            Weak<ocw_world::WorldPackage>,
            Weak<ocw_world::network::RoadNetwork>,
        );
        let held = |w: &World| -> Held {
            let pw = w.resource::<ocw_render::package::PackageWorld>();
            (
                Arc::downgrade(&pw.set),
                Arc::downgrade(pw.home()),
                Arc::downgrade(&w.resource::<connection::FreeRideSetup>().net),
            )
        };
        let freed = |h: &Held| {
            h.0.strong_count() == 0 && h.1.strong_count() == 0 && h.2.strong_count() == 0
        };
        let riding_grid = |w: &World| {
            w.get_resource::<crate::worlds::WorldInfo>()
                .is_some_and(|i| i.grid.is_some())
                && w.contains_resource::<connection::FreeRideSetup>()
                && client(w).rider_id().is_some()
        };
        for round in 1..=5 {
            run(
                &mut app,
                &format!("ride.switch --world \"{grid_url}\" --free-ride"),
            );
            assert!(update_until(&mut app, riding_grid), "{}", log_of(&app));
            let first = held(app.world());
            // The same grid loaded again: the first load is freed.
            run(&mut app, "ride.restart");
            assert!(
                update_until(&mut app, |w| riding_grid(w)
                    && !std::ptr::eq(
                        w.resource::<ocw_render::package::PackageWorld>()
                            .set
                            .as_ref(),
                        first.0.as_ptr()
                    )),
                "{}",
                log_of(&app)
            );
            assert!(
                update_until(&mut app, |_| freed(&first)),
                "round {round}: the grid loaded before is still alive (set {}, package {}, network {})",
                first.0.strong_count(),
                first.1.strong_count(),
                first.2.strong_count()
            );
            let second = held(app.world());
            // Away to a test route: the grid is freed.
            run(&mut app, "ride.switch --route hills");
            assert!(update_until(&mut app, |w| {
                !w.contains_resource::<crate::worlds::WorldInfo>() && client(w).rider_id().is_some()
            }));
            assert!(
                update_until(&mut app, |_| freed(&second)),
                "round {round}: the grid is still alive after the switch away (set {}, package {}, network {})",
                second.0.strong_count(),
                second.1.strong_count(),
                second.2.strong_count()
            );
            let c = ocw_render::memory::census(app.world_mut());
            assert_eq!(
                (c.world_sets, c.home_packages),
                (0, 0),
                "round {round}: {c:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&rides);
    }

    #[test]
    fn hosts_a_ride_on_a_streamed_grid_world() {
        use ocw_client::menu::pages::Page;
        use ocw_server::net::{ClientOptions, NetClient, ServerTrust};
        let (mut app, rides) = app("host-grid");
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        let version = "fictional-2pass";
        let (_site, grid_url, root_sha) = grid_site(&mut app, &rides, version);
        let log_of = |app: &App| app.world().resource::<ConsoleState>().log().join("\n");
        // 1. A ride opens the grid: kept with its routes.
        run(
            &mut app,
            &format!("ride.switch --world \"{grid_url}\" --free-ride"),
        );
        assert!(
            update_until(&mut app, |w| w
                .get_resource::<crate::worlds::WorldInfo>()
                .is_some_and(|i| i.grid.is_some())
                && client(w).rider_id().is_some()),
            "{}",
            log_of(&app)
        );
        let kept = ocw_worldstore::grids::KnownGrids::in_cache(&rides.join("no-cache")).load();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(kept[0].spec, grid_url);
        assert_eq!(kept[0].version.as_deref(), Some(version));
        assert_eq!(kept[0].routes, ["Long Road Out"]);
        // 2. Riding a test route, the wizard offers the kept grid.
        run(&mut app, "ride.switch --route hills");
        assert!(update_until(&mut app, |w| {
            !w.contains_resource::<crate::worlds::WorldInfo>() && client(w).rider_id().is_some()
        }));
        refresh_catalog(app.world_mut());
        let world_rows = host::rows(app.world(), Page::HostWorld).unwrap();
        assert_eq!(
            world_rows
                .iter()
                .map(|r| (r.label.as_str(), r.value.as_deref()))
                .collect::<Vec<_>>(),
            [("Streamtown", Some("chosen")), ("Test routes", None),]
        );
        let hosted = host::host_worlds(app.world_mut());
        assert!(
            hosted.iter().all(|h| h
                .spec
                .as_deref()
                .is_none_or(ocw_worldstore::stream::grid::is_grid_url)),
            "only grids and the test routes: {hosted:?}"
        );
        run(&mut app, "host.plan world 0");
        let route_rows = host::rows(app.world(), Page::HostRoute).unwrap();
        assert_eq!(
            route_rows
                .iter()
                .map(|r| r.label.as_str())
                .collect::<Vec<_>>(),
            ["Free ride", "Import GPX ...", "Long Road Out"]
        );
        // 3. Hosting it: the grid's version on the app's own server.
        run(&mut app, "host.plan route Long Road Out");
        run(&mut app, "host.plan bots 0");
        let port = std::net::UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let log = run(&mut app, &format!("host start --port {port}"));
        assert!(log.contains("hosting: loading"), "{log}");
        assert!(
            update_until(&mut app, |w| w.contains_resource::<host::Hosting>()
                && client(w).rider_id().is_some()),
            "{}",
            log_of(&app)
        );
        assert_eq!(
            app.world().resource::<Args>().world.as_deref(),
            Some(grid_url.as_str())
        );
        assert!(matches!(
            &app.world().resource::<CurrentRide>().choice,
            RideChoice::World { mode: WorldMode::Route(r), .. } if r == "Long Road Out"
        ));
        let links = app.world().resource::<host::Hosting>().links.clone();
        let link = ocw_protocol::join::JoinLink::parse(&links[0]).unwrap();
        assert_eq!(link.world.as_deref(), Some(grid_url.as_str()), "{links:?}");
        assert_eq!(link.route.as_deref(), Some("Long Road Out"));
        // A rider who joins hears the grid's version and root.
        let trust = ServerTrust::Pinned(
            ocw_server::net::tls::parse_fingerprint(link.cert.as_deref().unwrap()).unwrap(),
        );
        let addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        let guest =
            NetClient::connect(addr, "localhost", &trust, ClientOptions::default()).unwrap();
        guest.send(ocw_client::join::probe_hello(
            &crate::client::ClientCore::new(
                Route::test_loop(),
                "Guest Ada".to_string(),
                ocw_core::RiderProfile::default(),
            )
            .hello(),
        ));
        let welcome = std::sync::Mutex::new(None);
        assert!(update_until(&mut app, |_| {
            for bytes in guest.receive() {
                if let Ok(ocw_protocol::v1::server_message::Msg::Welcome(w)) =
                    ocw_protocol::decode_server(&bytes)
                {
                    *welcome.lock().unwrap() = Some(w);
                }
            }
            welcome.lock().unwrap().is_some()
        }));
        let grid = welcome
            .into_inner()
            .unwrap()
            .unwrap()
            .world_grid
            .expect("the Welcome names the grid");
        assert_eq!(grid.version, version);
        assert_eq!(grid.zone, "32N");
        assert_eq!(grid.root_sha256, root_sha.0.to_vec());
        run(&mut app, "host stop");
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// Ride → Host a ride on a grid no ride opened (spec 4.7.4 *The route
    /// list in the root*), at the app layer: `--streamed-world` names a
    /// made-up signed grid; the app reads its root alone – no block
    /// manifest, no graph block – and the wizard's route page lists the
    /// grid's route with its length from the root's route list.
    #[test]
    fn the_host_wizard_lists_a_never_opened_grids_routes_from_its_root() {
        use ocw_client::menu::pages::Page;
        let (mut app, rides) = app("host-grid-root");
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        let version = "fictional-roots";
        let (site, grid_url, _) = grid_site(&mut app, &rides, version);
        app.world_mut()
            .resource_mut::<Args>()
            .streamed_world
            .push(format!("Bea's Hills|{grid_url}"));
        refresh_catalog(app.world_mut());
        assert!(
            update_until(&mut app, |w| w
                .get_resource::<GridRoots>()
                .is_some_and(|r| r.idle() && r.got.contains_key(&grid_url))),
            "the root was read"
        );
        let got = app.world().resource::<GridRoots>().got[&grid_url].clone();
        let root = got.expect("a signed root with a route list");
        assert_eq!(root.world_id, "grid/32n/streamtown");
        assert_eq!(root.routes.len(), 1);
        // Only the root was fetched: no block manifest, no graph block.
        let paths: Vec<String> = site.log().iter().map(|l| l.path.clone()).collect();
        assert!(
            paths.iter().all(|p| p.ends_with("/root.json")),
            "only the root: {paths:?}"
        );
        let world_rows = host::rows(app.world(), Page::HostWorld).unwrap();
        assert_eq!(
            world_rows
                .iter()
                .map(|r| r.label.as_str())
                .collect::<Vec<_>>(),
            ["Bea's Hills", "Test routes"]
        );
        run(&mut app, "host.plan world 0");
        let route_rows = host::rows(app.world(), Page::HostRoute).unwrap();
        assert_eq!(
            route_rows
                .iter()
                .map(|r| (r.label.as_str(), r.value.as_deref()))
                .collect::<Vec<_>>(),
            [
                ("Free ride", Some("chosen")),
                ("Import GPX ...", None),
                ("Long Road Out", Some("1.5 km"))
            ]
        );
        assert!(
            !app.world().contains_resource::<crate::worlds::WorldInfo>(),
            "no ride opened it"
        );
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// Ride → Host a ride: the app's own server takes another rider over
    /// QUIC; the host sees them; Stop rides on alone.
    /// A guest whose app still loads the ride waits alone (spec 3.2.8 stage
    /// 10): the host and the bots of a hosted ride go on.
    #[test]
    fn a_guest_who_still_loads_holds_nobody_else() {
        use ocw_server::net::{ClientOptions, NetClient, ServerTrust};
        let (mut app, dir) = app("host-late-guest");
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        let port = std::net::UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        run(&mut app, "host.plan world 0");
        run(&mut app, "host.plan route loop");
        run(&mut app, "host.plan bots 1");
        run(&mut app, &format!("host start --port {port}"));
        assert!(update_until(&mut app, |w| w
            .contains_resource::<host::Hosting>()
            && client(w).rider_id().is_some()));
        let links = app.world().resource::<host::Hosting>().links.clone();
        let link = ocw_protocol::join::JoinLink::parse(&links[0]).unwrap();
        let trust = ServerTrust::Pinned(
            ocw_server::net::tls::parse_fingerprint(link.cert.as_deref().unwrap()).unwrap(),
        );
        let addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        let guest =
            NetClient::connect(addr, "localhost", &trust, ClientOptions::default()).unwrap();
        let mut late = crate::client::ClientCore::new(
            Route::test_loop(),
            "Bea Climber".to_string(),
            ocw_core::RiderProfile::default(),
        );
        late.wait_at_start();
        guest.send(ocw_client::join::probe_hello(&late.hello()));
        let at = |w: &World, bot: bool| {
            (w.resource::<RideView>().riders.iter())
                .find(|r| !r.is_local && (r.name != "Bea Climber") == bot)
                .map(|r| (r.state.distance, r.state.speed))
        };
        assert!(update_until(&mut app, |w| at(w, false).is_some()
            && at(w, true).is_some()));
        let (bot, _) = at(app.world(), true).unwrap();
        assert!(update_until(&mut app, |w| at(w, true)
            .is_some_and(|(d, _)| d > bot + 10.0)));
        assert_eq!(at(app.world(), false).unwrap().1, 0.0, "the guest waits");
        drop(guest);
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hosts_a_ride_and_stops() {
        use ocw_server::net::{ClientOptions, NetClient, ServerTrust};
        let (mut app, _) = app("host");
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        // An ephemeral port (tests): bind once to find a free one.
        let port = std::net::UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        run(&mut app, "host.plan world 0");
        run(&mut app, "host.plan route loop");
        run(&mut app, "host.plan weather fog");
        run(&mut app, "host.plan bots 0");
        let log = run(&mut app, &format!("host start --port {port}"));
        assert!(log.contains("hosting: loading"), "{log}");
        assert!(update_until(&mut app, |w| w
            .contains_resource::<host::Hosting>()
            && client(w).rider_id().is_some()));
        let links = app.world().resource::<host::Hosting>().links.clone();
        assert!(links[0].contains(&format!(":{port}?cert=")), "{links:?}");
        assert!(links[0].ends_with("&route=loop"), "{links:?}");
        assert!(run(&mut app, "host status").contains("hosting on UDP"));
        // Another rider joins by the link's fingerprint.
        let link = ocw_protocol::join::JoinLink::parse(&links[0]).unwrap();
        let trust = ServerTrust::Pinned(
            ocw_server::net::tls::parse_fingerprint(link.cert.as_deref().unwrap()).unwrap(),
        );
        let addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        let guest =
            NetClient::connect(addr, "localhost", &trust, ClientOptions::default()).unwrap();
        guest.send(ocw_client::join::probe_hello(
            &crate::client::ClientCore::new(
                Route::test_loop(),
                "Guest".to_string(),
                ocw_core::RiderProfile::default(),
            )
            .hello(),
        ));
        assert!(update_until(&mut app, |w| w
            .resource::<RideView>()
            .riders
            .len()
            == 2
            && matches!(
                w.resource::<ocw_ui::menu::MenuRideMode>().0,
                ocw_client::menu::model::RideMode::Hosting { riders: 2 }
            )));
        // A second start, or a join, while hosting: refused.
        assert!(run(&mut app, "host start").contains("already hosting"));
        assert!(run(&mut app, "join localhost").contains("stop hosting"));
        // So is a picked start, on the screen; the riders stay.
        run(
            &mut app,
            "world.open \"/no/such/world.ocwpkg\" --at 42.5,1.5",
        );
        assert!(update_until(&mut app, |w| w
            .resource::<RideView>()
            .app_message
            .as_deref()
            .is_some_and(
                |m| m.starts_with("This ride did not start: ") && m.contains("stop hosting first")
            )));
        assert!(app.world().contains_resource::<host::Hosting>());
        assert!(app.world().resource::<Loading>().0.is_none());
        // Stop: the guest's link closes, the host rides on alone.
        let log = run(&mut app, "host stop");
        assert!(log.contains("hosting stopped"), "{log}");
        assert!(!app.world().contains_resource::<host::Hosting>());
        assert!(update_until(&mut app, |_| matches!(
            guest.status(),
            ocw_server::net::LinkStatus::Closed(_)
        )));
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        assert_eq!(
            app.world().resource::<ocw_ui::menu::MenuRideMode>().0,
            ocw_client::menu::model::RideMode::Alone
        );
        // The port is free again: hosting can start again later.
        std::net::UdpSocket::bind(("0.0.0.0", port)).expect("the port was closed");
    }

    /// What a hosting starts beside its server, made up in `dir` (new): a
    /// `livekit-server` that writes its process id to `pid` and waits, and
    /// a router in memory with its table; the voice server's ports.
    #[cfg(unix)]
    pub(crate) fn fake_host_services(
        world: &mut World,
        dir: &Path,
    ) -> (
        ocw_server::portmap::RouterTable,
        ocw_server::voice::launcher::VoicePorts,
    ) {
        use ocw_server::hosting::VoicePlan;
        use ocw_server::voice::launcher::{LaunchOptions, VoicePorts};
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        let bin = dir.join("livekit-server");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\necho $$ > '{0}/pid'\ntouch '{0}/ready'\nexec sleep 1000\n",
                dir.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let free_tcp = || {
            std::net::TcpListener::bind("0.0.0.0:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port()
        };
        let free_udp = || {
            std::net::UdpSocket::bind("0.0.0.0:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port()
        };
        let mut ports = VoicePorts {
            signal: free_tcp(),
            tcp: free_tcp(),
            udp: free_udp(),
        };
        while ports.tcp == ports.signal {
            ports.tcp = free_tcp();
        }
        let marker = dir.join("ready");
        let launch = LaunchOptions {
            ports,
            ready_timeout: Duration::from_secs(5),
            probe: std::sync::Arc::new(move |_| marker.exists()),
            ..LaunchOptions::new(bin, dir.join("state"))
        };
        let router = ocw_server::portmap::MemoryRouter {
            external: Some("81.2.69.160".parse().unwrap()),
            ..Default::default()
        };
        let table = router.table.clone();
        world.insert_resource(host::HostServicesFor {
            voice: Mutex::new(Some(VoicePlan {
                launch,
                public_host: None,
            })),
            router: Mutex::new(Some(router.discover())),
        });
        (table, ports)
    }

    /// Whether the fake voice server of [`fake_host_services`] in `dir`
    /// runs.
    #[cfg(unix)]
    pub(crate) fn fake_voice_runs(dir: &Path) -> bool {
        std::fs::read_to_string(dir.join("pid")).is_ok_and(|pid| {
            std::process::Command::new("kill")
                .args(["-0", pid.trim()])
                .status()
                .is_ok_and(|s| s.success())
        })
    }

    /// Host a ride with voice and the router (spec §7.1.6 V2): the hosting
    /// starts the voice server (a fake `livekit-server`) through the
    /// launcher and opens the ports on the router (one in memory); the
    /// join link names the router's public address, the hosted server
    /// offers voice, the pages list the ports; Stop ends the voice server
    /// and removes the mappings.
    #[cfg(unix)]
    #[test]
    fn hosting_starts_the_voice_server_and_opens_the_router_ports() {
        let (mut app, _) = app("host-voice");
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        let dir = std::env::temp_dir().join(format!("ocw-host-voice-{}", std::process::id()));
        let (table, ports) = fake_host_services(app.world_mut(), &dir);
        let port = std::net::UdpSocket::bind("0.0.0.0:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        run(&mut app, "host.plan world 0");
        run(&mut app, "host.plan route loop");
        run(&mut app, "host.plan bots 0");
        let log = run(&mut app, &format!("host start --port {port}"));
        assert!(log.contains("hosting: loading"), "{log}");
        assert!(update_until(&mut app, |w| w
            .contains_resource::<host::Hosting>()
            && client(w).rider_id().is_some()
            && client(w).voice_offered()));
        // The internet's link first: the router's public address.
        let links = app.world().resource::<host::Hosting>().links.clone();
        assert!(
            links[0].starts_with(&format!("ocw://81.2.69.160:{port}?cert=")),
            "{links:?}"
        );
        // The game's and the voice server's ports on the router.
        let mapped: Vec<(String, u16)> = table.lock().unwrap().keys().cloned().collect();
        for want in [
            ("UDP".to_owned(), port),
            ("TCP".to_owned(), ports.signal),
            ("TCP".to_owned(), ports.tcp),
            ("UDP".to_owned(), ports.udp),
        ] {
            assert!(mapped.contains(&want), "{want:?} in {mapped:?}");
        }
        // The pages: the ports, the router's result, the hint.
        let status = run(&mut app, "host status");
        assert!(
            status.contains(&format!("TCP {} (voice signalling)", ports.signal)),
            "{status}"
        );
        assert!(status.contains("router: opened (UPnP)"), "{status}");
        assert!(status.contains("riders from the internet reach 81.2.69.160"));
        let rows = host::rows(app.world(), ocw_client::menu::pages::Page::HostLink).unwrap();
        let ports_row = rows.iter().find(|r| r.label == "Ports").unwrap();
        assert!(
            ports_row
                .value
                .as_deref()
                .unwrap()
                .contains(&format!("voice TCP {}", ports.signal)),
            "{ports_row:?}"
        );
        assert!(fake_voice_runs(&dir), "the voice server runs while hosting");
        // Stop: the voice server ends, the router's ports close.
        assert!(run(&mut app, "host stop").contains("hosting stopped"));
        assert!(update_until(&mut app, |_| !fake_voice_runs(&dir)
            && table.lock().unwrap().is_empty()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// *Voice* off on the Options page (spec §7.1.7 Q15): the hosting
    /// starts no voice server (the fake one never runs) and opens no
    /// voice ports, the hosted server offers no voice, the pages say so;
    /// the switch is remembered (setting `host.voice`).
    #[cfg(unix)]
    #[test]
    fn hosting_with_voice_off_starts_no_voice_server() {
        use ocw_server::hosting::VoicePlan;
        use ocw_server::voice::launcher::LaunchOptions;
        use std::os::unix::fs::PermissionsExt;
        let (mut app, _) = app("host-novoice");
        if !app
            .world()
            .contains_resource::<ocw_ui::settings::UserSettings>()
        {
            app.world_mut()
                .insert_resource(ocw_ui::settings::UserSettings::default());
        }
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        let dir = std::env::temp_dir().join(format!("ocw-host-novoice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("livekit-server");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\ntouch '{}/ran'\nexec sleep 1000\n",
                dir.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let router = ocw_server::portmap::MemoryRouter {
            external: Some("81.2.69.160".parse().unwrap()),
            ..Default::default()
        };
        let table = router.table.clone();
        app.world_mut().insert_resource(host::HostServicesFor {
            voice: Mutex::new(Some(VoicePlan {
                launch: LaunchOptions::new(bin, dir.join("state")),
                public_host: None,
            })),
            router: Mutex::new(Some(router.discover())),
        });
        let port = std::net::UdpSocket::bind("0.0.0.0:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        run(&mut app, "host.plan world 0");
        run(&mut app, "host.plan route loop");
        run(&mut app, "host.plan bots 0");
        let log = run(&mut app, "host.plan voice off");
        assert!(log.contains("no voice chat on this ride"), "{log}");
        assert!(!ocw_ui::settings::setting_on(app.world(), "host.voice"));
        let options = host::rows(app.world(), ocw_client::menu::pages::Page::HostOptions).unwrap();
        let row = options
            .iter()
            .find(|r| r.label == "Voice")
            .expect("Voice row");
        assert_eq!(row.value.as_deref(), Some("off"));
        let summary =
            host::text(app.world(), ocw_client::menu::pages::Page::HostSummary).join("\n");
        assert!(summary.contains("No voice on this ride"), "{summary}");
        let log = run(&mut app, &format!("host start --port {port}"));
        assert!(log.contains("hosting: loading"), "{log}");
        assert!(update_until(&mut app, |w| w
            .contains_resource::<host::Hosting>()
            && client(w).rider_id().is_some()));
        assert!(
            !client(app.world()).voice_offered(),
            "no voice on the hosted ride"
        );
        // Only the game's port on the router, no voice server ran.
        let mapped: Vec<(String, u16)> = table.lock().unwrap().keys().cloned().collect();
        assert_eq!(mapped, [("UDP".to_owned(), port)], "{mapped:?}");
        assert!(!dir.join("ran").exists(), "the voice server never started");
        let status = run(&mut app, "host status");
        assert!(status.contains("no voice"), "{status}");
        assert!(!status.contains("voice signalling"), "{status}");
        assert!(run(&mut app, "host stop").contains("hosting stopped"));
        assert!(update_until(&mut app, |_| table.lock().unwrap().is_empty()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Spec 4.7.4 *The join of a grid world*, at the app's layer (11.4.3
    /// T4): the user's bug of 2026-12-13 – the test server rides the
    /// streamed grid and its join info names `world: grid/32n`,
    /// `world_grid_version` and the root's SHA-256; the join failed with
    /// "which is not installed here". Rooms on such grids are joined until
    /// they are gone (4.7.5 *The earth is the only published map*). Here a
    /// made-up signed grid on a local files site and an in-memory server
    /// riding it:
    /// 0. without an address in the join info nothing is guessed: said;
    /// 1. `join public` streams the version from the address the join info
    ///    gives (`world_manifest`) and joins;
    /// 2. a rider who already rides that grid joins a plain link
    ///    (`world=grid/32n`, no URL) with it – no catalogue entry;
    /// 3. a server on another build of the version (another root) is
    ///    refused, saying the version; a link that does not say where the
    ///    map is fails plainly.
    #[test]
    fn joins_a_server_on_a_grid_world() {
        use ocw_client::join::JoinState;
        use ocw_world::grid::{files, root};
        use ocw_world::manifest::{RootKeyPair, SigningKeyPair};
        let (mut app, rides) = app("join-grid");
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let root_key = RootKeyPair::from_seed("Grid join test root", [41; 32]);
        let cert = root_key.certify(
            "grid join test key",
            SigningKeyPair::public_key_of([42; 32]),
            now - 3600,
            now + 86_400,
        );
        let key = SigningKeyPair::new([42; 32], cert).unwrap();
        std::fs::create_dir_all(&rides).unwrap();
        let root_file = rides.join("grid-root.pub.json");
        std::fs::write(&root_file, root_key.public().to_json()).unwrap();
        {
            let mut args = app.world_mut().resource_mut::<Args>();
            args.trust_root.push(root_file);
            args.random_start = Some(false);
        }
        // Streamtown as a grid zone of UTM 32N, version "fictional-2pass".
        let version = "fictional-2pass";
        let mut pkg = crate::world_stream::tests::package();
        pkg.set_projection(ocw_world::geo::Projection::Utm(ocw_world::geo::UtmFrame {
            zone: ocw_world::geo::UtmZone::new(32, false).unwrap(),
            easting0: 766_000.0,
            northing0: 5_232_000.0,
        }));
        let pkg = ocw_world::WorldPackage::from_bytes(&pkg.to_bytes()).unwrap();
        let (zone, grid_files) = files::grid_files(&pkg).unwrap();
        let index = files::GridIndex {
            format: files::INDEX_FORMAT,
            version: version.into(),
            source: pkg.name.clone(),
            zones: vec![zone],
        };
        let built = root::build(Some(&index), None, version, now - 60).unwrap();
        let root_json = root::to_signed_json(&built.root, &key);
        let root_sha = ocw_world::manifest::sha256(root_json.as_bytes());
        let mut site_files: Vec<(String, Vec<u8>)> = grid_files
            .iter()
            .chain(built.files.iter())
            .map(|(p, b)| (format!("worlds/grid/{version}/{p}"), b.clone()))
            .collect();
        site_files.push((
            format!("worlds/grid/{version}/{}", root::ROOT_FILE),
            root_json.clone().into_bytes(),
        ));
        site_files.push((
            format!("worlds/grid/{}", root::LATEST_FILE),
            format!("{version}\n").into_bytes(),
        ));
        // The server loads the same version from files on its computer.
        let disk = rides.join("server-files");
        for (p, b) in &site_files {
            let f = disk.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b).unwrap();
        }
        let site = ocw_worldstore::serve::RangeServer::memory(site_files);
        let opts = crate::worlds::load_options(app.world().resource::<Args>()).unwrap();
        let server_spec = disk.join(format!("worlds/grid/{version}"));
        let (course, change) =
            ocw_server::worlds::load_course(server_spec.to_str().unwrap(), None, &opts, false, 1)
                .unwrap();
        let grid = change.grid.clone().expect("a grid world");
        assert_eq!(grid.root_sha256, root_sha.0.to_vec());
        assert_eq!(
            change.package_id, "grid/32n/streamtown",
            "the shared grid world id"
        );
        let net = match course {
            ocw_server::Course::FreeRide { net, .. } => net,
            _ => panic!("a free ride"),
        };
        let (addr, fp, stop, thread) = world_server(net.clone(), Some(grid.clone()));
        let port = addr.port();
        // The test server's join info (2026-12-13), on the files site.
        let info = format!(
            r#"{{"join": "ocw://127.0.0.1:{port}?cert={fp}&world=grid/32n",
                "world": "grid/32n", "world_sha256": "{root_sha}",
                "world_grid_version": "{version}"}}"#
        );
        let named = info.replacen(
            '{',
            &format!(
                "{{\"world_manifest\": \"{}/worlds/grid/{version}/root.json\", ",
                site.url()
            ),
            1,
        );
        let serve = |info: String| {
            public::PublicFetcher(std::sync::Arc::new(move |_: &str| Ok(info.clone())))
        };
        app.insert_resource(serve(info));
        let join_info = format!("{}/join.json", site.url());
        app.insert_resource(settings_with(&[(
            ocw_client::public::SETTING,
            join_info.as_str(),
        )]));
        let grid_url = format!("{}/worlds/grid/{version}/root.json#32N", site.url());
        let joined = |w: &World| matches!(join_state(w), JoinState::Joined { .. });
        let log_of = |app: &App| app.world().resource::<ConsoleState>().log().join("\n");
        // 0. No address: said, and nothing asked of the site.
        run(&mut app, "join public");
        assert!(
            update_until(&mut app, |w| {
                let log = w.resource::<ConsoleState>().log().join("\n");
                log.contains("does not say where it is")
            }),
            "{}",
            log_of(&app)
        );
        assert!(site.log().is_empty(), "{:?}", site.log());
        app.insert_resource(serve(named));
        // 1. The public join streams the server's grid version and joins.
        run(&mut app, "join public");
        assert!(
            update_until(&mut app, |w| joined(w)),
            "{:?} {}",
            join_state(app.world()),
            log_of(&app)
        );
        assert_eq!(
            app.world().resource::<Args>().world.as_deref(),
            Some(grid_url.as_str())
        );
        assert_eq!(client(app.world()).world_grid(), Some(&grid));
        assert!(
            site.log().iter().any(|l| l.path.ends_with("root.json")),
            "the root came from the address in the join info"
        );
        // 2. Riding that grid, a plain link (no URL, the link of the
        // join info's `join`) joins with it.
        run(&mut app, "leave");
        assert!(update_until(&mut app, |w| {
            matches!(join_state(w), JoinState::Idle) && w.resource::<Args>().server.is_none()
        }));
        assert!(update_until(&mut app, |w| client(w).world_grid() == Some(&grid)));
        app.world_mut().remove_resource::<public::PublicFetcher>();
        app.insert_resource(public::PublicFetcher(std::sync::Arc::new(|_: &str| {
            Err("no join info in this step".to_string())
        })));
        run(
            &mut app,
            &format!("join \"ocw://127.0.0.1:{port}?cert={fp}&world=grid/32n\""),
        );
        assert!(
            update_until(&mut app, |w| joined(w)),
            "{:?} {}",
            join_state(app.world()),
            log_of(&app)
        );
        assert!(
            log_of(&app).contains("the server rides the grid loaded here")
                || app.world().resource::<Args>().world.as_deref() == Some(grid_url.as_str()),
            "{}",
            log_of(&app)
        );
        assert_eq!(client(app.world()).world_grid(), Some(&grid));
        run(&mut app, "leave");
        assert!(update_until(&mut app, |w| {
            matches!(join_state(w), JoinState::Idle) && w.resource::<Args>().server.is_none()
        }));
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        thread.join().unwrap();
        // 3. A server on another build of the version (another root):
        // the root streamed is not the server's – refused, plainly.
        let mut other = grid.clone();
        other.root_sha256 = vec![0xee; 32];
        let (addr, fp, stop, thread) = world_server(net.clone(), Some(other));
        let port = addr.port();
        let world = grid_url.replace(':', "%3A").replace('/', "%2F");
        let world = world.replace('#', "%23");
        run(
            &mut app,
            &format!("join \"ocw://127.0.0.1:{port}?cert={fp}&world={world}\""),
        );
        assert!(update_until(&mut app, |w| matches!(
            join_state(w),
            JoinState::Failed { .. }
        )));
        let failed = match join_state(app.world()) {
            JoinState::Failed { why, .. } => why.message(),
            s => panic!("{s:?}"),
        };
        assert!(
            failed.contains("differs from the server's")
                && failed.contains(&format!("version {version} (root eeeeeeee…)")),
            "{failed}"
        );
        assert!(
            app.world().resource::<Args>().server.is_none(),
            "the ride goes on alone"
        );
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        thread.join().unwrap();
        // Another version, by a link without an address.
        let course = ocw_client::join::ServerCourse {
            world: Some(("Streamtown".into(), net.fingerprint())),
            free_ride: true,
            graph_route: String::new(),
            route_id: String::new(),
            grid: Some(ocw_protocol::v1::WorldGridId {
                version: "fictional-3pass".into(),
                root_sha256: vec![0xab; 32],
                zone: "32N".into(),
                blocks: Vec::new(),
                earth: false,
                start: None,
            }),
            ..Default::default()
        };
        let link = ocw_protocol::join::JoinLink::parse("ocw://localhost?world=grid/32n").unwrap();
        let why = join::course_choice_for(app.world_mut(), &link, &course)
            .unwrap_err()
            .message();
        assert!(
            why.contains("Streamtown (grid/32n, version fictional-3pass (root abababab…))")
                && why.contains(&format!("you ride grid/32n, version {version}"))
                && why.contains("ask its host for a new link"),
            "{why}"
        );
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// Spec 4.7.5 *A join opens the earth at the session's place*, at the
    /// app's layer (11.4.3 T4): from a review of 2026-12-27, an app and a
    /// server on the same earth version, the join refused with "your copy
    /// of … differs from the server's (… its road graph is not the same)".
    /// The roads of an earth ride are read around the place it was opened
    /// at, and the app joined with the earth it rode, opened at its own
    /// place. Here a made-up earth with three places on a local files site
    /// and a server at the first: joined out of a ride off the earth, out
    /// of rides at the two other places (one in the server's zone), and by
    /// a plain link, also of a server that names no place in its Welcome
    /// (up to 0.2.17).
    #[test]
    fn joins_an_earth_server_whatever_place_of_the_earth_is_ridden() {
        use ocw_client::join::JoinState;
        use ocw_worldstore::stream::grid::start_suffix;
        use ocw_worldstore::stream::made_up::{self, earth};
        let (mut app, rides) = app("join-earth");
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        let files = rides.join("site");
        let folder = files.join("worlds/earth");
        let now = ocw_worldstore::now_unix_s() - 60;
        // 130 km north of Vaduz: the same zone, no built land between.
        let mut north = made_up::frame();
        north.northing0 += 130_000.0;
        let north = earth::strip_at("Made-up northern strip", north, "Europe/Vaduz");
        earth::merge(&folder, "andorra", &earth::andorra(), now);
        earth::merge(&folder, "north", &north, now + 1);
        let (version, sha) = earth::merge(&folder, "vaduz", &earth::vaduz(), now + 2);
        let root = rides.join("earth-root.pub.json");
        std::fs::write(&root, earth::root_key().public().to_json()).unwrap();
        {
            let mut args = app.world_mut().resource_mut::<Args>();
            args.trust_root.push(root);
            args.random_start = Some(false);
        }
        let site = ocw_worldstore::serve::RangeServer::dir(&files, "127.0.0.1:0").unwrap();
        let at = earth::on_road(&earth::vaduz(), 6000.0);
        let opts = crate::worlds::load_options(app.world().resource::<Args>()).unwrap();
        let (course, change, _) = ocw_server::worlds::load_course_from(
            &format!("{}/root.json{}", folder.display(), start_suffix(at.0, at.1)),
            ocw_server::worlds::CourseRoute::Free,
            &opts,
            false,
            1,
            true,
            None,
        )
        .unwrap();
        let grid = change.grid.clone().expect("the earth");
        assert!(grid.earth);
        let ocw_server::Course::FreeRide { net, .. } = course else {
            panic!("a free ride");
        };
        let earth_url = format!("{}/worlds/earth", site.url());
        let pinned = format!(
            "{earth_url}/versions/{version}.json{}",
            start_suffix(at.0, at.1)
        );
        let log_of = |app: &App| app.world().resource::<ConsoleState>().log().join("\n");
        let join = |app: &mut App, line: &str| -> Result<(), String> {
            run(app, line);
            assert!(update_until(app, |w| matches!(
                join_state(w),
                JoinState::Joined { .. } | JoinState::Failed { .. }
            )));
            if let JoinState::Failed { why, .. } = join_state(app.world()) {
                return Err(why.message());
            }
            assert!(update_until(app, |w| client(w).rider_id().is_some()));
            assert!(on_the_server(app.world()));
            let n = client(app.world()).stats().snapshots;
            assert!(update_until(app, |w| client(w).stats().snapshots > n + 3));
            assert_eq!(client(app.world()).world_version_note(), None);
            run(app, "leave");
            assert!(update_until(app, |w| {
                matches!(join_state(w), JoinState::Idle) && w.resource::<Args>().server.is_none()
            }));
            Ok(())
        };
        let ride_at = |app: &mut App, spec: &str| {
            run(app, &format!("ride.switch --world \"{spec}\" --free-ride"));
            assert!(
                update_until(app, |w| {
                    w.resource::<Args>().world.as_deref() == Some(spec)
                        && client(w).rider_id().is_some()
                }),
                "{}",
                log_of(app)
            );
        };
        let andorra = earth::on_road(&earth::andorra(), 3000.0);
        let north = earth::on_road(&north, 3000.0);
        let elsewhere = [
            format!(
                "{earth_url}/versions/{version}.json{}",
                start_suffix(andorra.0, andorra.1)
            ),
            format!("{earth_url}/root.json{}", start_suffix(north.0, north.1)),
        ];
        for older in [false, true] {
            let mut says = grid.clone();
            if older {
                says.start = None;
            }
            let (addr, fp, stop, thread) = world_server(net.clone(), Some(says));
            let port = addr.port();
            // The server's join info, as `ocw-server` on the earth writes it.
            let info = serde_json::json!({
                "join": format!("ocw://127.0.0.1:{port}?cert={fp}&world=grid/32n/vaduz"),
                "world": "grid/32n/vaduz",
                "world_sha256": sha.to_string(),
                "earth_version": version,
                "earth_root_sha256": sha.to_string(),
                "earth_root": format!("{earth_url}/root.json"),
                "start": {"lat": at.0, "lon": at.1, "name": "Vaduz"},
            })
            .to_string();
            app.insert_resource(public::PublicFetcher(std::sync::Arc::new(
                move |_: &str| Ok(info.clone()),
            )));
            let join_info = format!("{}/join.json", site.url());
            app.insert_resource(settings_with(&[(
                ocw_client::public::SETTING,
                join_info.as_str(),
            )]));
            run(&mut app, "ride.switch --route loop");
            assert!(update_until(&mut app, |w| {
                w.resource::<Args>().world.is_none() && client(w).rider_id().is_some()
            }));
            assert_eq!(join(&mut app, "join public"), Ok(()), "off the earth");
            for spec in &elsewhere {
                let what = format!("older server: {older}, riding {spec}");
                ride_at(&mut app, spec);
                assert_eq!(join(&mut app, "join public"), Ok(()), "{what}");
                let here = app.world().resource::<Args>().world.clone();
                assert_eq!(here.as_deref(), Some(pinned.as_str()), "{what}");
                ride_at(&mut app, spec);
                let link =
                    format!("join \"ocw://127.0.0.1:{port}?cert={fp}&world=grid/32n/vaduz\"");
                assert_eq!(join(&mut app, &link), Ok(()), "a plain link, {what}");
            }
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
            thread.join().unwrap();
        }
        // A map that really differs is still refused, and the ride here
        // goes on: the server's version with other content than the files
        // site's, and the same root with another road graph.
        let mut other_root = grid.clone();
        other_root.root_sha256[0] ^= 1;
        let (other_course, ..) = ocw_server::worlds::load_course_from(
            &format!(
                "{}/root.json{}",
                folder.display(),
                start_suffix(andorra.0, andorra.1)
            ),
            ocw_server::worlds::CourseRoute::Free,
            &opts,
            false,
            1,
            true,
            None,
        )
        .unwrap();
        let ocw_server::Course::FreeRide { net: other_net, .. } = other_course else {
            panic!("a free ride");
        };
        let spec = &elsewhere[0];
        ride_at(&mut app, spec);
        for (net, says, why) in [
            (net.clone(), other_root, "another version or build"),
            (other_net, grid.clone(), "its road graph is not the same"),
        ] {
            let (addr, fp, stop, thread) = world_server(net, Some(says));
            let link = format!(
                "join \"ocw://127.0.0.1:{}?cert={fp}&world=grid/32n/vaduz\"",
                addr.port()
            );
            let e = join(&mut app, &link).expect_err(why);
            assert!(e.contains(why) && e.contains("Open rooms"), "{e}");
            let args = app.world().resource::<Args>();
            assert_eq!(args.world.as_deref(), Some(spec.as_str()), "{why}");
            assert!(args.server.is_none(), "{why}");
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
            thread.join().unwrap();
        }
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// Spec 4.7.5 E4a, as the rider sees it: a switch to a grid world
    /// whose root needs a newer app keeps the ride and shows "This world
    /// needs Open Cycling World X.Y or newer – please update" as the
    /// app's notice; the same root without `min_app` is not refused for
    /// its version.
    #[test]
    fn a_world_for_a_newer_app_asks_for_an_update() {
        let (mut app, _) = app("newer");
        let dir = std::env::temp_dir().join(format!("ocw-newer-app-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.join(ocw_world::grid::root::ROOT_FILE);
        std::fs::write(
            &root,
            r#"{"signed":{"format":1,"min_app":"999.1","version":"v1","created_unix_s":1,"source":"made up","zones":[],"manifests":[],"a_newer_field":{"made_up":true}}}"#,
        )
        .unwrap();
        let log = run(
            &mut app,
            &format!("ride.switch --world \"{}\"", root.display()),
        );
        assert!(log.contains("loading"), "{log}");
        assert!(update_until(&mut app, |w| w
            .resource::<Loading>()
            .0
            .is_none()));
        let w = app.world();
        assert_eq!(
            w.resource::<RideView>().app_message.as_deref(),
            Some("This world needs Open Cycling World 999.1 or newer – please update")
        );
        assert_eq!(client(w).route().name(), Route::test_loop().name());
        assert!(!w.resource::<CurrentRide>().switched);
        // It stays on the screen: the HUD's message system (which writes
        // `app_message` every frame) shows it from the ride notices.
        assert_eq!(
            app.world_mut()
                .resource_mut::<crate::ride_file::RideNotice>()
                .message(0.0),
            Some("This world needs Open Cycling World 999.1 or newer – please update")
        );
        // Without min_app the version is no reason (it fails later: the
        // made-up root has no zones).
        let e = load_failed_notice("root.json: the grid has no zones");
        assert_eq!(
            e,
            "Could not load the ride: root.json: the grid has no zones"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_switch_keeps_the_ride() {
        let (mut app, _) = app("bad");
        let missing = std::env::temp_dir().join("ocw-no-such.ocwpkg");
        let log = run(
            &mut app,
            &format!("ride.switch --world \"{}\"", missing.display()),
        );
        assert!(log.contains("loading"), "{log}");
        assert!(update_until(&mut app, |w| w
            .resource::<Loading>()
            .0
            .is_none()));
        let w = app.world();
        assert!(
            w.resource::<ConsoleState>()
                .log()
                .iter()
                .any(|l| l.starts_with("ride switch failed")),
            "{:?}",
            w.resource::<ConsoleState>().log()
        );
        assert_eq!(client(w).route().name(), Route::test_loop().name());
        assert!(!w.resource::<CurrentRide>().switched);
        assert!(w.resource::<RideView>().app_message.is_some());
        // Bad options are refused at once.
        let log = run(&mut app, "ride.switch --route Valley");
        assert!(log.contains("not a test route"), "{log}");
        // Without a world package there is nothing to match a GPX onto.
        let log = run(&mut app, "ride.import-gpx some.gpx");
        assert!(log.contains("no world package loaded"), "{log}");
    }

    /// A world package signed by a throwaway user key (test only; a
    /// fictional name), written into `dir`.
    fn user_signed_package(dir: &Path) -> PathBuf {
        use ocw_world::manifest::{
            Attribution, Manifest, RootKeyPair, SignedManifest, SigningKeyPair,
        };
        use ocw_world::package::{Tile, TileKey};
        let now = ocw_worldstore::now_unix_s();
        let root = RootKeyPair::from_seed("Ada Rider", [131; 32]);
        let cert = root.certify(
            "Ada Rider",
            SigningKeyPair::public_key_of([132; 32]),
            now - 3600,
            now + 3600,
        );
        let key = SigningKeyPair::new([132; 32], cert)
            .unwrap()
            .with_root(root.public())
            .unwrap();
        let tile = TileKey { x: 0, z: 0 };
        let bytes = ocw_world::WorldPackage {
            name: "Ada's Mini".into(),
            origin: (47.0, 9.5),
            tile_size_m: 1000.0,
            samples: 2,
            tiles: [(
                tile,
                Tile {
                    key: tile,
                    heights: vec![0.0; 4],
                    roads: Vec::new(),
                },
            )]
            .into(),
            graph: None,
            routes: Vec::new(),
            region: None,
            time_zone: None,
            landuse: None,
            buildings: None,
            bridges: None,
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        }
        .to_bytes();
        std::fs::create_dir_all(dir).unwrap();
        let mut m = Manifest::new(
            "user/ada/mini",
            "Ada's Mini",
            1,
            now,
            "test",
            vec![Attribution::openstreetmap()],
        )
        .unwrap();
        m.add_file("ada-mini.ocwpkg", &bytes).unwrap();
        let p = dir.join("ada-mini.ocwpkg");
        std::fs::write(&p, &bytes).unwrap();
        std::fs::write(
            dir.join("ada-mini.ocwpkg.manifest.json"),
            SignedManifest::signed(&m, &key).to_json(),
        )
        .unwrap();
        p
    }

    /// Spec §4.7 *User keys*: a world signed by a key nobody here trusts
    /// is not loaded; the trust dialog asks (Cancel focused), and
    /// declining keeps the ride.
    #[test]
    fn a_world_by_an_unknown_user_key_asks_first() {
        let (mut app, rides) = app("trust");
        let pkg = user_signed_package(&rides.join("worlds"));
        let log = run(&mut app, &format!("world switch \"{}\"", pkg.display()));
        assert!(log.contains("(unverified name)"), "{log}");
        let dialog = app.world().resource::<ocw_ui::trust::TrustDialog>();
        let r = dialog.request.as_ref().expect("asks");
        assert_eq!(r.claimed_signer, "Ada Rider");
        assert!(!dialog.shared);
        // Nothing is loading; the menu shows the dialog.
        assert!(app.world().resource::<Pending>().0.is_none());
        for _ in 0..3 {
            app.update();
        }
        let menu = &app.world().resource::<crate::menu::MenuState>().menu;
        assert_eq!(
            menu.page(),
            Some(ocw_client::menu::model::Page::ConfirmTrust)
        );
        assert_eq!(menu.focus(), 2, "Cancel");
        // Enter on Cancel: declined, the ride goes on.
        run(&mut app, "menu select");
        for _ in 0..3 {
            app.update();
        }
        assert!(
            !app.world()
                .resource::<ocw_ui::trust::TrustDialog>()
                .is_pending()
        );
        assert!(app.world().resource::<Pending>().0.is_none());
        assert!(
            app.world()
                .resource::<ConsoleState>()
                .log()
                .iter()
                .any(|l| l.contains("did not trust")),
            "{:?}",
            app.world().resource::<ConsoleState>().log()
        );
        assert_eq!(
            client(app.world()).route().name(),
            Route::test_loop().name()
        );
        // Declining remembers nothing: the next try asks again.
        let log = run(&mut app, &format!("world switch \"{}\"", pkg.display()));
        assert!(log.matches("(unverified name)").count() >= 2, "{log}");
        assert!(
            app.world()
                .resource::<ocw_ui::trust::TrustDialog>()
                .is_pending()
        );
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// One world (spec 4.7.5 E6 part 2, O2 (a)): World → Where to ride
    /// reached through the menu lists the places and Download for
    /// offline – no test routes, no worlds of this computer, no Download
    /// worlds; the test routes ride from the console (`--route`).
    #[test]
    fn where_to_ride_lists_no_test_routes_and_no_worlds() {
        let (mut app, _) = app("menu");
        for line in ["menu open", "menu down", "menu down", "menu select"] {
            run(&mut app, line);
        }
        run(&mut app, "menu select");
        app.update();
        app.update();
        assert_eq!(
            app.world().resource::<crate::menu::MenuState>().menu.page(),
            Some(ocw_client::menu::model::Page::Sub(
                ocw_client::menu::pages::Page::Worlds
            ))
        );
        assert!(listed(app.world(), ocw_client::menu::places::SEARCH));
        assert!(listed(app.world(), ocw_client::menu::offline_area::ENTRY));
        for gone in ["Test route", "Download worlds", "World details"] {
            assert!(!listed(app.world(), gone), "{gone}");
        }
        // The test route still rides from the console.
        run(&mut app, "menu close");
        run(&mut app, "ride.switch --route hills");
        assert!(update_until(&mut app, |w| w
            .resource::<CurrentRide>()
            .switched
            && w.resource::<Loading>().0.is_none()));
        assert_eq!(
            client(app.world()).route().name(),
            Route::test_hills().name()
        );
    }

    /// A shared ride (`--server`): the switch is the server's; test routes
    /// and own route files are not offered, a world is asked for by id.
    #[test]
    fn a_remote_ride_asks_the_server() {
        let (mut app, _) = app("remote");
        app.world_mut().resource_mut::<Args>().server = Some("127.0.0.1:1".into());
        let log = run(&mut app, "ride.switch --route hills");
        assert!(
            log.contains("test routes and route files only alone"),
            "{log}"
        );
        let log = run(
            &mut app,
            "ride.switch --world \"/nowhere/blackforest.ocwpkg\" --free-ride",
        );
        assert!(
            log.contains("asked the server to ride blackforest.ocwpkg"),
            "{log}"
        );
        assert!(
            app.world().resource::<Loading>().0.is_none(),
            "nothing loads locally"
        );
        // A streamed world has no name the server knows: said, not asked for
        // by the last part of its URL.
        for spec in [
            "https://files.invalid/worlds/grid/v1/root.json#32N",
            "https://files.invalid/worlds/earth/versions/2026.12.21.3.json#47.141000,9.521000",
            "https://files.invalid/worlds/pkg/andorra.json",
            "/srv/grid/v1/root.json#32N",
        ] {
            let choice = RideChoice::World {
                world: spec.into(),
                mode: WorldMode::FreeRide { start: None },
            };
            let e = server_request(&[], &choice).unwrap_err();
            assert!(
                e.contains("cannot switch to a streamed world"),
                "{spec}: {e}"
            );
        }
        let log = run(
            &mut app,
            "ride.switch --world \"https://files.invalid/worlds/earth/root.json#47.141,9.521\" --free-ride",
        );
        assert!(log.contains("cannot switch to a streamed world"), "{log}");
        assert!(!log.contains("to ride root.json"), "{log}");
        // The request: the package's id when it has a manifest.
        let mut e = world::tests::catalog().worlds[1].clone();
        e.spec = "/kiosk/bf.ocwpkg".into();
        let route = RideChoice::World {
            world: e.spec.clone(),
            mode: WorldMode::Route("Freiburg - Schauinsland".into()),
        };
        assert_eq!(
            server_request(std::slice::from_ref(&e), &route).unwrap(),
            (
                "europe/blackforest".into(),
                Some("Freiburg - Schauinsland".into())
            )
        );
        let mine =
            std::env::temp_dir().join(format!("ocw-own-{}.ocw-graph-route", std::process::id()));
        std::fs::write(&mine, "x").unwrap();
        let own = RideChoice::World {
            world: e.spec.clone(),
            mode: WorldMode::Route(mine.display().to_string()),
        };
        assert!(
            server_request(&[e], &own)
                .unwrap_err()
                .contains("your own routes")
        );
    }

    /// A shared ride for the app on a networked game server at 127.0.0.1
    /// ([`Args::server`] set, as `--server` starts it): its host, or a guest
    /// of Bea's.
    struct Shared {
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
        _host: Option<ocw_server::net::NetClient>,
    }

    impl Drop for Shared {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    fn share(app: &mut App, as_host: bool) -> Shared {
        use ocw_server::net::{ClientOptions, NetClient, ServerTrust};
        let (addr, fp, stop, thread) = crate::connection::tests::remote_server(1);
        let bea = (!as_host).then(|| {
            let trust = ServerTrust::Pinned(ocw_server::net::tls::parse_fingerprint(&fp).unwrap());
            let c =
                NetClient::connect(addr, "localhost", &trust, ClientOptions::default()).unwrap();
            c.send(
                crate::client::ClientCore::new(
                    Route::test_loop(),
                    "Bea Climber".to_string(),
                    ocw_core::RiderProfile::default(),
                )
                .hello(),
            );
            // Her Welcome: she is the host.
            assert!(update_until(app, |_| !c.receive().is_empty()));
            c
        });
        {
            let mut args = app.world_mut().resource_mut::<Args>();
            args.server = Some(addr.to_string());
            args.server_cert = Some(fp);
        }
        connection::start_session_with(app.world_mut(), Route::test_loop(), false);
        app.world_mut().resource_mut::<ConsoleState>().permission = Permission::User;
        assert!(update_until(app, |w| client(w).rider_id().is_some()
            && client(w).stats().snapshots > 3));
        assert_eq!(client(app.world()).may_switch_world(), as_host);
        Shared {
            stop,
            thread: Some(thread),
            _host: bea,
        }
    }

    fn on_the_server(w: &World) -> bool {
        let link = w.resource::<connection::Link>();
        let server = link.server.lock().unwrap();
        match &*server {
            connection::ServerLink::Remote(c) => {
                matches!(c.status(), ocw_server::net::LinkStatus::Connected { .. })
            }
            _ => false,
        }
    }

    /// The world list of a test site on this computer (`…/worlds/`), read
    /// from it with the app's trusted keys.
    pub(crate) fn list_of(app: &App, site: &str) -> ocw_ui::world_list::WorldListSource {
        use ocw_worldstore::world_list::{ListCache, ListFetch, ListTrust};
        let opts = crate::worlds::load_options(app.world().resource::<Args>()).unwrap();
        let url = format!("{site}/worlds/catalogue.json");
        ocw_ui::world_list::WorldListSource {
            url,
            kept: None,
            open: streamed::open,
            fetch: std::sync::Arc::new(move |url, inbox| {
                let trust = ListTrust {
                    trust: opts.trust.clone(),
                    now_unix_s: opts.now_unix_s,
                    policy: ocw_world::manifest::UnsignedPolicy::Refuse,
                };
                let got = ListFetch::with(&url, trust, ListCache::default()).run(get_local);
                *inbox.lock().unwrap() = Some(got);
            }),
        }
    }

    /// GET of a file of a test site (`http://127.0.0.1:…`).
    fn get_local(url: &str) -> ocw_worldstore::world_list::Answer {
        use ocw_worldstore::world_list::Answer;
        use std::io::{Read, Write};
        let got = || -> std::io::Result<Vec<u8>> {
            let at = url.strip_prefix("http://").and_then(|u| u.split_once('/'));
            let (host, path) = at.ok_or(std::io::ErrorKind::InvalidInput)?;
            let mut s = std::net::TcpStream::connect(host)?;
            write!(
                s,
                "GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
            )?;
            let mut all = Vec::new();
            s.read_to_end(&mut all)?;
            Ok(all)
        };
        let all = match got() {
            Ok(all) => all,
            Err(e) => return Answer::Failed(e.to_string()),
        };
        match all.windows(4).position(|w| w == b"\r\n\r\n") {
            Some(end) if all.starts_with(b"HTTP/1.1 200") => Answer::Body(all[end + 4..].to_vec()),
            Some(_) => Answer::Missing,
            None => Answer::Failed("no answer".into()),
        }
    }

    /// The menu's *Change the ride?* is open for a start alone in a shared
    /// ride and says what happens; *Ride now*.
    fn ride_now(app: &mut App) {
        let page = app.world().resource::<crate::menu::MenuState>().menu.page();
        assert_eq!(
            page,
            Some(ocw_client::menu::model::Page::ConfirmSwitch),
            "{:?}",
            menu_items(app)
        );
        let v = app.world().resource::<ocw_render::menu::MenuView>().clone();
        assert!(
            v.text
                .iter()
                .any(|t| t.starts_with("You leave the shared ride and ride there alone.")),
            "{:?}",
            v.text
        );
        assert_eq!(v.items[v.focused], "Ride now");
        menu(app, "select");
        assert!(
            !app.world()
                .resource::<crate::menu::MenuState>()
                .menu
                .is_open()
        );
    }

    /// After [`ride_now`]: alone in the picked world near (lat, lon).
    fn rides_alone_near(app: &mut App, spec: &str, (lat, lon): (f64, f64), within_km: f64) {
        assert!(
            update_until(app, |w| {
                // The shared ride stays until the picked world has loaded.
                assert!(
                    w.resource::<Pending>().0.is_none() || w.resource::<Args>().server.is_some()
                );
                w.resource::<Args>().server.is_none()
                    && client(w).rider_id().is_some()
                    && ocw_ui::places::here(w).is_some()
            }),
            "still on the server: {}",
            app.world().resource::<ConsoleState>().log().join("\n")
        );
        let w = app.world();
        let args = w.resource::<Args>();
        assert_eq!(args.server_cert, None);
        assert_eq!(args.world.as_deref(), Some(spec));
        assert!(!on_the_server(w));
        assert_eq!(w.resource::<ConsoleState>().permission, Permission::Dev);
        assert!(w.get_resource::<crate::worlds::WorldInfo>().is_some());
        let at = ocw_ui::places::here(w).unwrap();
        let km = ocw_client::menu::places::distance_km(at, (lat, lon));
        assert!(km < within_km, "{km} km from the place: {at:?}");
        let log = w.resource::<ConsoleState>().log().join("\n");
        assert!(!log.contains("asked the server"), "{log}");
        assert!(!log.contains("no world"), "{log}");
    }

    /// The report of 2026-12-24 (*Ride now* closed the menu and nothing
    /// happened), where the rider met it: on a server, as its host and as a
    /// guest, a point picked on the globe rides there alone, in the picked
    /// zone of the grid, and the rider has left the shared ride.
    #[test]
    fn a_start_picked_on_the_globe_in_a_shared_ride_rides_there_alone() {
        for as_host in [true, false] {
            let (mut app, rides) = app(if as_host { "pick-host" } else { "pick-guest" });
            let (_site, spec) = earth_site(&mut app, &rides);
            let _shared = share(&mut app, as_host);
            let at = pick_beside_the_road(&mut app);
            ride_now(&mut app);
            rides_alone_near(
                &mut app,
                &format!("{spec}#{:.6},{:.6}", at.0, at.1),
                at,
                0.2,
            );
            let _ = std::fs::remove_dir_all(&rides);
        }
    }

    /// In the menu: a point 20 m beside the road of [`earth_site`], picked on the globe, and *Ride from here*.
    fn pick_beside_the_road(app: &mut App) -> (f64, f64) {
        use ocw_worldstore::stream::made_up::earth;
        let (lat, lon) = earth::on_road(&earth::vaduz(), 3000.0);
        let at = (lat + 0.00018, lon);
        run(app, "menu worlds");
        assert!(update_until(app, list_loaded));
        let said = run(app, &format!("world.pick {} {}", at.0, at.1));
        assert!(said.contains("Ride from here"), "{said}");
        app.update();
        let row = reveal(app, ocw_client::menu::streamed::RIDE_FROM_HERE);
        focus_at(app, row);
        menu(app, "select");
        at
    }

    /// The server went away and the app is reconnecting when the rider picks
    /// a start: the ride alone starts, and "reconnecting" does not stay on
    /// its screen (it hid every other line there).
    #[test]
    fn a_start_picked_while_reconnecting_takes_its_line_off_the_screen() {
        let (mut app, rides) = app("pick-reconnecting");
        let (_site, spec) = earth_site(&mut app, &rides);
        let shared = share(&mut app, true);
        drop(shared);
        let line = |w: &World| w.resource::<connection::LinkNotice>().0.clone();
        assert!(
            update_until(&mut app, |w| line(w)
                .is_some_and(|l| l.contains("econnecting"))),
            "{:?}",
            line(app.world())
        );
        let at = pick_beside_the_road(&mut app);
        ride_now(&mut app);
        rides_alone_near(
            &mut app,
            &format!("{spec}#{:.6},{:.6}", at.0, at.1),
            at,
            0.2,
        );
        for _ in 0..5 {
            app.update();
        }
        assert_eq!(line(app.world()), None);
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// A made-up earth (the strip near Vaduz) on a local files site, trusted
    /// and listed by `app`: the site and its version's address.
    fn earth_site(
        app: &mut App,
        rides: &std::path::Path,
    ) -> (ocw_worldstore::serve::RangeServer, String) {
        use ocw_worldstore::stream::made_up::earth;
        let files = rides.join("site");
        let folder = files.join("worlds/earth");
        let now = ocw_worldstore::now_unix_s();
        earth::merge(&folder, "vaduz", &earth::vaduz(), now - 60);
        let root = rides.join("earth-root.pub.json");
        std::fs::write(&root, earth::root_key().public().to_json()).unwrap();
        app.world_mut().resource_mut::<Args>().trust_root.push(root);
        let site = ocw_worldstore::serve::RangeServer::dir(&files, "127.0.0.1:0").unwrap();
        app.insert_resource(list_of(app, &site.url()));
        let version = earth::read_root(&folder).unwrap().0.version;
        let spec = format!("{}/worlds/earth/versions/{version}.json", site.url());
        (site, spec)
    }

    /// The same for a featured place on the earth, whose spec names the
    /// place itself (`VERSION.json#LAT,LON`).
    #[test]
    fn a_featured_place_in_a_shared_ride_rides_there_alone() {
        for as_host in [true, false] {
            let (mut app, rides) = app(if as_host { "earth-host" } else { "earth-guest" });
            let (_site, spec) = earth_site(&mut app, &rides);
            let _shared = share(&mut app, as_host);
            run(&mut app, "menu worlds");
            assert!(update_until(&mut app, list_loaded));
            run(&mut app, "menu places-featured");
            app.update();
            let row = reveal(&mut app, "Vaduz");
            focus_at(&mut app, row);
            menu(&mut app, "select");
            ride_now(&mut app);
            let place = ocw_client::menu::places::featured()
                .into_iter()
                .find(|p| p.name == "Vaduz")
                .unwrap();
            let spec = format!("{spec}#{:.6},{:.6}", place.lat, place.lon);
            // The made-up strip's road runs about 2 km north of the town.
            rides_alone_near(&mut app, &spec, (place.lat, place.lon), 3.0);
            let _ = std::fs::remove_dir_all(&rides);
        }
    }

    /// A picked world that does not load: the shared ride goes on, still
    /// connected, and the reason is on the screen.
    #[test]
    fn a_picked_world_that_does_not_load_keeps_the_shared_ride() {
        let (mut app, rides) = app("pick-fails");
        // Listed, but its files are gone from the site.
        let gone = ocw_worldstore::serve::RangeServer::memory(Vec::new());
        let site = format!("{}/worlds", gone.url());
        let files = streamed_site_bf()
            .into_iter()
            .map(|(u, b)| (u.replace("https://files.invalid/worlds", &site), b))
            .collect();
        app.insert_resource(ocw_ui::world_list::memory_source(
            &format!("{site}/catalogue.json"),
            files,
            streamed::open,
        ));
        let _shared = share(&mut app, true);
        let before = app.world().resource::<Args>().server.clone();
        run(&mut app, "menu worlds");
        assert!(update_until(&mut app, list_loaded));
        run(&mut app, "world.pick 48.85 8.41");
        app.update();
        let row = reveal(&mut app, ocw_client::menu::streamed::RIDE_FROM_HERE);
        focus_at(&mut app, row);
        menu(&mut app, "select");
        ride_now(&mut app);
        assert!(
            update_until(&mut app, |w| w
                .resource::<RideView>()
                .app_message
                .as_deref()
                .is_some_and(|m| m.starts_with("Could not load the ride: ")
                    && m.ends_with("You are still in the shared ride."))),
            "{:?}",
            app.world().resource::<RideView>().app_message
        );
        let w = app.world();
        assert_eq!(w.resource::<Args>().server, before);
        assert!(on_the_server(w));
        assert!(w.resource::<Loading>().0.is_none());
        let n = client(w).stats().snapshots;
        assert!(update_until(&mut app, |w| client(w).stats().snapshots > n + 3));
        assert_eq!(
            client(app.world()).route().name(),
            Route::test_loop().name()
        );
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// The loading line says where the ride starts, not the world's URL.
    #[test]
    fn the_loading_line_names_the_picked_place() {
        let (app, rides) = app("loading-label");
        let label = |world: &str, start| {
            let choice = RideChoice::World {
                world: world.into(),
                mode: WorldMode::FreeRide { start },
            };
            streamed::place_label(app.world(), &choice)
        };
        let vaduz = ocw_client::menu::places::featured()
            .into_iter()
            .find(|p| p.name == "Vaduz")
            .unwrap();
        let earth = "https://files.invalid/worlds/earth/versions/2026.12.21.3.json";
        let spec = format!("{earth}#{:.6},{:.6}", vaduz.lat, vaduz.lon);
        assert_eq!(label(&spec, None).as_deref(), Some("Vaduz"));
        let spec = format!("{earth}#-12.500000,8.250000");
        assert_eq!(label(&spec, None).as_deref(), Some("12.5000 S, 8.2500 E"));
        let grid = "https://files.invalid/worlds/grid/v1/root.json#32N";
        let at = StartAt::Local([7000.0, 520.0]);
        // A map nobody listed.
        assert_eq!(label(grid, Some(at)).as_deref(), Some("The map"));
        assert_eq!(label(grid, None).as_deref(), Some("The map"));
        assert_eq!(label("/kiosk/bf.ocwpkg", None), None);
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// The host's package switch is still the server's; its refusal comes
    /// after the menu has closed and is on the screen.
    #[test]
    fn a_refused_world_request_is_said_on_the_screen() {
        let (mut app, rides) = app("refused");
        let _shared = share(&mut app, true);
        let log = run(
            &mut app,
            "ride.switch --world \"/nowhere/blackforest.ocwpkg\" --free-ride",
        );
        assert!(log.contains("asked the server to ride"), "{log}");
        let said = "The ride was not changed: no world \"blackforest.ocwpkg\"";
        assert!(
            update_until(&mut app, |w| w
                .resource::<RideView>()
                .app_message
                .as_deref()
                == Some(said)),
            "{:?}",
            app.world().resource::<RideView>().app_message
        );
        assert!(on_the_server(app.world()));
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// The host switches the world while a ride alone loads: the change
    /// waits, and a load that fails follows the host (here to a world that
    /// is not installed, which is said).
    #[test]
    fn a_world_change_waits_for_the_ride_being_loaded() {
        let (mut app, _) = app("follow-waits");
        let (tx, rx) = std::sync::mpsc::channel();
        let alone = Follow {
            name: "the picked world".into(),
            sha256: Vec::new(),
            graph_hash: None,
            then: Then::Alone,
            hint: None,
        };
        app.world_mut().resource_mut::<Pending>().0 = Some(Load {
            done: Mutex::new(rx),
            follow: Some(alone),
            place: String::new(),
            progress: Default::default(),
            got: Mutex::default(),
            covered: 0,
        });
        app.world_mut()
            .resource_mut::<connection::WorldChangeInbox>()
            .0 = Some(ocw_protocol::v1::WorldChange {
            package_id: "europe/atlantis".into(),
            version: 2,
            name: "Atlantis".into(),
            ..Default::default()
        });
        app.update();
        let waits = |a: &App| {
            a.world()
                .resource::<connection::WorldChangeInbox>()
                .0
                .is_some()
        };
        assert!(waits(&app));
        let args = app.world().resource::<Args>().clone();
        assert!(tx.send((args, Err("made up".into()))).is_ok());
        assert!(update_until(&mut app, |w| w
            .resource::<connection::WorldChangeInbox>()
            .0
            .is_none()));
        let log = app.world().resource::<ConsoleState>().log().join("\n");
        assert!(log.contains("ride switch failed: made up"), "{log}");
        assert!(
            log.contains("Atlantis") && log.contains("not installed"),
            "{log}"
        );
    }

    /// The server switched the world: the client loads the same package
    /// (found by id and version among the installed ones) and joins again;
    /// a package that is not installed is reported, nothing loads.
    #[test]
    fn a_world_change_of_the_server_is_followed() {
        let (mut app, _) = app("follow");
        app.world_mut()
            .resource_mut::<connection::WorldChangeInbox>()
            .0 = Some(ocw_protocol::v1::WorldChange {
            package_id: "europe/atlantis".into(),
            version: 2,
            name: "Atlantis".into(),
            ..Default::default()
        });
        app.update();
        let msg = app.world().resource::<RideView>().app_message.clone();
        assert!(
            msg.as_deref()
                .is_some_and(|m| m.contains("Atlantis") && m.contains("not installed")),
            "{msg:?}"
        );
        assert!(app.world().resource::<Loading>().0.is_none());
        assert!(
            app.world()
                .resource::<connection::WorldChangeInbox>()
                .0
                .is_none()
        );
    }

    /// Spec 2.7 Q2 (a): a route the server sent as an edge list (the
    /// host's library route) is kept as a route file that the ride loads –
    /// the same edges on this package –, and a kept library file names its
    /// library id and version (what the host sends with the edges).
    #[test]
    fn a_sent_route_is_kept_as_a_route_file_of_the_same_edges() {
        use ocw_world::graph::EdgeId;
        use ocw_world::{GraphRoute, RouteStep};
        let (app, _) = app("sent-route");
        let args = app.world().resource::<Args>().clone();
        let net = line_network();
        let route = GraphRoute {
            name: "Ada's climb".into(),
            steps: vec![
                RouteStep::Edge {
                    id: EdgeId(100),
                    from_m: 10.0,
                    to_m: 200.0,
                },
                RouteStep::Edge {
                    id: EdgeId(101),
                    from_m: 0.0,
                    to_m: 150.0,
                },
            ],
            is_loop: false,
            off_road: Default::default(),
        };
        let wire = ocw_protocol::route_edges_to_wire(&route, Some(("example/ada-climb", 3)));
        let file =
            library::keep_sent_route(&args, &wire, Some(("Example Land", net.fingerprint())))
                .unwrap();
        assert!(
            file.ends_with("shared/ada-s-climb.route"),
            "{}",
            file.display()
        );
        let plan = setup::read_graph_route(&file, &net, "Example Land").unwrap();
        assert_eq!(GraphRoute::from_plan(&plan, &net), route);
        let kept = library::cache(&args)
            .dir()
            .join("example")
            .join("ada-climb")
            .join("3")
            .join("route.gpx");
        assert_eq!(
            library::library_of(&args, &kept),
            Some(("example/ada-climb".to_string(), 3))
        );
        assert_eq!(library::library_of(&args, &file), None);
    }

    /// A straight road 0 – 1 – 2 along x (400 m), as a package's network.
    fn line_network() -> std::sync::Arc<ocw_world::RoadNetwork> {
        use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
        let vertices = vec![[0.0, 0.0], [200.0, 0.0], [400.0, 0.0]];
        let edges = [(0u32, 1u32), (1, 2)]
            .iter()
            .enumerate()
            .map(|(i, &(a, b))| Edge {
                id: EdgeId(100 + i as u64),
                from: VertexId(a),
                to: VertexId(b),
                points: vec![vertices[a as usize], vertices[b as usize]],
                class: RoadClass::Residential,
                name: None,
                width_m: 5.0,
                bridge: false,
                tunnel: false,
                dead_end_m: None,
                boundary: false,
                oneway: Oneway::No,
                bike: Default::default(),
                osm_way: i as i64,
                profile: Vec::new(),
            })
            .collect();
        let graph = RoadGraph {
            vertices,
            edges,
            boundary_vertices: Default::default(),
        };
        std::sync::Arc::new(ocw_world::RoadNetwork::new(graph))
    }

    #[test]
    fn gpx_import_matches_onto_the_package_and_saves_a_route() {
        let (mut app, rides) = app("gpx");
        let origin = (47.1, 9.5);
        app.world_mut().resource_mut::<CurrentRide>().world = Some(CurrentWorld {
            spec: "example.ocwpkg".into(),
            file: None,
            name: "Example Land".into(),
            routes: Vec::new(),
            net: Some(line_network()),
            projection: ocw_world::geo::Projection::local(origin.0, origin.1),
            details: world::WorldDetails::default(),
        });
        // A GPS track along the road, 30 m to 370 m.
        let proj = ocw_world::geo::Projection::local(origin.0, origin.1);
        let mut gpx = String::from("<gpx><trk><name>Along the road</name><trkseg>");
        for i in 0..=34 {
            let (lat, lon) = proj.unproject([30.0 + f64::from(i) * 10.0, 1.5]);
            gpx.push_str(&format!("<trkpt lat=\"{lat:.7}\" lon=\"{lon:.7}\"/>"));
        }
        gpx.push_str("</trkseg></trk></gpx>");
        std::fs::create_dir_all(&rides).unwrap();
        let file = rides.join("track.gpx");
        std::fs::write(&file, gpx).unwrap();
        let dir = rides.join("routes");
        let rule = import_rule(app.world());
        assert_eq!(rule, ocw_world::OffRoadRule::default());
        let out = import_gpx(app.world_mut(), &file, &dir, false, rule).unwrap();
        assert!(out.contains("Along the road"), "{out}");
        let routes = catalog::user_routes(&dir, "Example Land");
        assert_eq!(routes.len(), 1, "{out}");
        assert_eq!(routes[0].name, "Along the road");
        assert!((routes[0].length_m - 340.0).abs() < 20.0, "{routes:?}");
        // The saved route resolves on the package's network.
        let plan = setup::read_graph_route(&routes[0].path, &line_network(), "Example Land");
        assert!(plan.is_ok(), "{plan:?}");
        // Listed under Navi → Routes as one of yours.
        refresh_catalog(app.world_mut());
        // --ride starts the switch to it.
        let out = import_gpx(app.world_mut(), &file, &dir, true, rule).unwrap();
        assert!(out.contains("loading example, route"), "{out}");
        assert!(app.world().resource::<Loading>().0.is_some());
    }

    /// Navi → GPX import with the off-road rule set in the dialog (spec
    /// 2.7 Q3 (d)) and a GPX that starts in a car park off the road (Q1
    /// (b)): the saved route keeps the rule and starts on the terrain; the
    /// report says so; a stricter rule turns the same car park into road.
    #[test]
    fn gpx_import_keeps_the_dialogs_off_road_rule_and_an_off_road_start() {
        let (mut app, rides) = app("gpx-offroad");
        let origin = (47.1, 9.5);
        app.world_mut().resource_mut::<CurrentRide>().world = Some(CurrentWorld {
            spec: "example.ocwpkg".into(),
            file: None,
            name: "Example Land".into(),
            routes: Vec::new(),
            net: Some(line_network()),
            projection: ocw_world::geo::Projection::local(origin.0, origin.1),
            details: world::WorldDetails::default(),
        });
        // A car park 45 m south of the road at x = 60, then along it.
        let proj = ocw_world::geo::Projection::local(origin.0, origin.1);
        let mut pts: Vec<[f64; 2]> = (0..4).map(|i| [60.0, 45.0 - f64::from(i) * 4.0]).collect();
        pts.extend((0..=30).map(|i| [60.0 + f64::from(i) * 10.0, 1.0]));
        let mut gpx = String::from("<gpx><trk><trkseg>");
        for p in &pts {
            let (lat, lon) = proj.unproject(*p);
            gpx.push_str(&format!("<trkpt lat=\"{lat:.7}\" lon=\"{lon:.7}\"/>"));
        }
        gpx.push_str("</trkseg></trk></gpx>");
        std::fs::create_dir_all(&rides).unwrap();
        let file = rides.join("car-park.gpx");
        std::fs::write(&file, gpx).unwrap();
        // The dialog's rows set the settings (as their left / right do).
        let mut us = ocw_ui::settings::UserSettings::default();
        us.settings.set("route.offroad_min_m", "120").unwrap();
        us.settings.set("route.offroad_away_m", "25").unwrap();
        app.insert_resource(us);
        let rule = import_rule(app.world());
        assert_eq!(rule, ocw_world::OffRoadRule::new(120.0, 25.0));
        let dir = rides.join("routes");
        let out = import_gpx(app.world_mut(), &file, &dir, false, rule).unwrap();
        assert!(out.contains("off-road start 1"), "{out}");
        assert!(
            out.contains("off-road from 120 m, 25 m from the roads"),
            "{out}"
        );
        let routes = catalog::user_routes(&dir, "Example Land");
        let text = std::fs::read_to_string(&routes[0].path).unwrap();
        assert!(text.contains("offroad 120.0 25.0"), "{text}");
        assert!(text.contains("track to 100 "), "{text}");
        let plan =
            setup::read_graph_route(&routes[0].path, &line_network(), "Example Land").unwrap();
        assert_eq!(plan.off_road, rule);
        assert!(plan.starts_off_road());
        // 50 m from the roads: the car park is "on the road" and the route
        // starts at the road.
        let strict = ocw_world::OffRoadRule::new(120.0, 50.0);
        let dir2 = rides.join("routes-strict");
        let out = import_gpx(app.world_mut(), &file, &dir2, false, strict).unwrap();
        assert!(!out.contains("off-road start"), "{out}");
        let routes = catalog::user_routes(&dir2, "Example Land");
        let plan =
            setup::read_graph_route(&routes[0].path, &line_network(), "Example Land").unwrap();
        assert!(!plan.starts_off_road());
        assert_eq!(plan.off_road, strict);
    }

    /// Navi → Routes with the route library (spec 2.7 *The route
    /// library*): a local test `routes.json` in the world cache lists its
    /// route of the loaded world once beside the package's (its twin of a
    /// package route and another world's route are not listed); choosing
    /// it downloads it from the library, checks its SHA-256, keeps it and
    /// rides it as a GPX route; a file that does not match is refused with
    /// a note in the list.
    #[test]
    fn the_route_list_shows_and_rides_a_library_route() {
        use ocw_world::manifest::{RootKeyPair, SigningKeyPair};
        use ocw_worldstore::route_library::{LibraryRoute, RouteIndex};
        let (mut app, rides) = app("library");
        let origin = (47.1, 9.5);
        let proj = ocw_world::geo::Projection::local(origin.0, origin.1);
        app.world_mut().resource_mut::<CurrentRide>().world = Some(CurrentWorld {
            spec: "example.ocwpkg".into(),
            file: None,
            name: "Example Land".into(),
            routes: vec![world::RouteInfo {
                name: "Valley sprint".into(),
                length_m: 400.0,
                climb_m: None,
            }],
            net: Some(line_network()),
            projection: proj,
            details: world::WorldDetails {
                id: "fiction/example".into(),
                ..world::WorldDetails::default()
            },
        });
        // The library's root, trusted by this run (`--trust-root`).
        let now = ocw_worldstore::now_unix_s();
        let root = RootKeyPair::from_seed("Route library test root", [31; 32]);
        let cert = root.certify(
            "route library test key",
            SigningKeyPair::public_key_of([32; 32]),
            now - 3600,
            now + 86_400,
        );
        let key = SigningKeyPair::new([32; 32], cert).unwrap();
        std::fs::create_dir_all(&rides).unwrap();
        let root_file = rides.join("library-root.pub.json");
        std::fs::write(&root_file, root.public().to_json()).unwrap();
        app.world_mut()
            .resource_mut::<Args>()
            .trust_root
            .push(root_file);
        // A GPS track along the road, 30 m to 370 m.
        let mut gpx = String::from("<gpx><trk><name>Along the road</name><trkseg>");
        for i in 0..=34 {
            let (lat, lon) = proj.unproject([30.0 + f64::from(i) * 10.0, 1.5]);
            gpx.push_str(&format!("<trkpt lat=\"{lat:.7}\" lon=\"{lon:.7}\"/>"));
        }
        gpx.push_str("</trkseg></trk></gpx>");
        let entry = |id: &str, world: &str, name: &str, bytes: &[u8]| LibraryRoute {
            id: id.into(),
            version: 1,
            world: world.into(),
            name: name.into(),
            length_m: 340.0,
            climb_m: 0.0,
            sha256: ocw_world::manifest::sha256(bytes).to_string(),
            size: bytes.len() as u64,
            path: LibraryRoute::standard_path(id, 1),
        };
        let index = RouteIndex::new(
            now - 60,
            vec![
                entry(
                    "example/along-the-road",
                    "fiction/example",
                    "Along the road",
                    gpx.as_bytes(),
                ),
                // The package's own route: listed once (the package's).
                entry(
                    "example/valley-sprint",
                    "fiction/example",
                    "Valley Sprint",
                    gpx.as_bytes(),
                ),
                // Another world's.
                entry("hills/ridge", "fiction/hills", "Hill ridge", gpx.as_bytes()),
                // Its file on the site is not the one signed for.
                entry(
                    "example/bent",
                    "fiction/example",
                    "Bent road",
                    gpx.as_bytes(),
                ),
            ],
        );
        let site = ocw_worldstore::serve::RangeServer::memory([
            (
                "routes/example/along-the-road/1/route.gpx".to_string(),
                gpx.clone().into_bytes(),
            ),
            (
                "routes/example/bent/1/route.gpx".to_string(),
                gpx.replace("Along", "Bent!").into_bytes(),
            ),
        ]);
        app.insert_resource(library::RouteLibrarySite {
            url: format!("{}/routes/routes.json", site.url()),
        });
        // The cached copy of routes.json (offline: no fetch of it here).
        let cache = library::cache(app.world().resource::<Args>());
        std::fs::create_dir_all(cache.dir()).unwrap();
        std::fs::write(cache.dir().join("routes.json"), index.to_signed_json(&key)).unwrap();
        refresh_catalog(app.world_mut());
        let labels = |w: &World| -> Vec<String> {
            pages::rows(
                crate::settings::pages::Page::Routes,
                &w.resource::<RideCatalog>().0,
            )
            .iter()
            .map(|r| format!("{}: {}", r.label, r.value.clone().unwrap_or_default()))
            .collect()
        };
        assert_eq!(
            labels(app.world()),
            [
                "Valley sprint: 0.4 km",
                "Along the road: 0.3 km, download",
                "Bent road: 0.3 km, download",
            ]
        );
        // An unsigned routes.json is not used.
        std::fs::write(cache.dir().join("routes.json"), index.to_unsigned_json()).unwrap();
        refresh_catalog(app.world_mut());
        assert_eq!(labels(app.world()), ["Valley sprint: 0.4 km"]);
        std::fs::write(cache.dir().join("routes.json"), index.to_signed_json(&key)).unwrap();
        // Chosen: downloaded, checked, kept and ridden.
        let out = run(&mut app, "ride.library-route example/along-the-road");
        assert!(out.contains("downloading Along the road"), "{out}");
        assert!(update_until(&mut app, |w| {
            w.resource::<Loading>()
                .0
                .as_deref()
                .is_some_and(|l| l.contains("GPX route"))
        }));
        let kept = cache.cached(&index.routes[0]).expect("kept");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), gpx);
        refresh_catalog(app.world_mut());
        assert!(
            labels(app.world()).contains(&"Along the road: 0.3 km, library".to_string()),
            "{:?}",
            labels(app.world())
        );
        // The bent file: refused, not kept, a note in the list.
        app.world_mut().resource_mut::<Pending>().0 = None;
        app.world_mut().resource_mut::<Loading>().0 = None;
        let out = run(&mut app, "ride.library-route example/bent");
        assert!(out.contains("downloading Bent road"), "{out}");
        assert!(update_until(&mut app, |w| {
            w.resource::<library::LibraryDownload>().error.is_some()
        }));
        assert!(cache.cached(&index.routes[3]).is_none());
        let l = labels(app.world());
        assert!(
            l.iter().any(|r| r.starts_with("Library route failed")),
            "{l:?}"
        );
        // Another world's route is not ridden here.
        let out = run(&mut app, "ride.library-route hills/ridge");
        assert!(out.contains("not of the loaded world"), "{out}");
    }

    /// A graph route on `line_network` for package `pkg` (`None`: no
    /// package line), from edge 100 onto edge 101.
    fn studio_route(name: &str, pkg: Option<&str>, edge2: u64) -> String {
        ocw_world::GraphRoute {
            name: name.into(),
            steps: vec![
                ocw_world::RouteStep::Edge {
                    id: ocw_world::graph::EdgeId(100),
                    from_m: 0.0,
                    to_m: 200.0,
                },
                ocw_world::RouteStep::Edge {
                    id: ocw_world::graph::EdgeId(edge2),
                    from_m: 0.0,
                    to_m: 200.0,
                },
            ],
            is_loop: false,
            off_road: Default::default(),
        }
        .to_text(pkg.map(|p| (p, 0x1234)))
    }

    /// Spec 16H Q19 (a): the user's routes come from `routes/` next to the
    /// package (OCW Studio's *Save route*) and from `<data dir>/ocw/routes/`;
    /// a file for another package is not listed, a broken one or one off
    /// these roads is skipped with a note; both sources are marked "yours".
    #[test]
    fn user_routes_come_from_next_to_the_package_and_the_data_dir() {
        let base = std::env::temp_dir().join(format!("ocw-q19-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let pkg_dir = base.join("worlds");
        let studio = pkg_dir.join("routes");
        let data = base.join("data").join("routes");
        std::fs::create_dir_all(&studio).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let w = |p: PathBuf, text: String| std::fs::write(p, text).unwrap();
        // Next to the package: OCW Studio's routes (and a sibling's).
        w(
            studio.join("ada-s-loop.ocwroute"),
            studio_route("Ada's loop", Some("Example Land"), 101),
        );
        w(
            studio.join("bea-s-climb.ocwroute"),
            studio_route("Bea's climb", Some("Other_Land"), 101),
        );
        w(
            studio.join("torn.ocwroute"),
            "ocw-graph-route 1\nname Torn\nedge x\n".into(),
        );
        w(
            studio.join("off-road.ocwroute"),
            studio_route("Off road", Some("Example Land"), 999),
        );
        w(studio.join("notes.txt"), "not a route".into());
        // The data directory: an imported GPX route and a studio fallback.
        w(
            data.join("Along_the_road.ocw-graph-route"),
            studio_route("Along the road", None, 101),
        );
        w(
            data.join("cy-s-sprint.ocwroute"),
            studio_route("Cy's sprint", Some("Example_Land"), 101),
        );
        // An unreadable "file": a folder with a route's name.
        std::fs::create_dir_all(data.join("folder.ocwroute")).unwrap();

        let file = pkg_dir.join("example.ocwpkg");
        let dirs = catalog::route_dirs(Some(&file), Some(&data));
        assert_eq!(
            dirs,
            [
                (studio.clone(), catalog::RouteSource::NextToPackage),
                (data.clone(), catalog::RouteSource::DataDir)
            ]
        );
        let net = line_network();
        let scan = catalog::scan_user_routes(&dirs, "Example Land", Some(&*net));
        let got: Vec<(&str, catalog::RouteSource)> = scan
            .routes
            .iter()
            .map(|r| (r.name.as_str(), r.source))
            .collect();
        assert_eq!(
            got,
            [
                ("Ada's loop", catalog::RouteSource::NextToPackage),
                ("Along the road", catalog::RouteSource::DataDir),
                ("Cy's sprint", catalog::RouteSource::DataDir),
            ],
            "Bea's climb is for another package: not listed"
        );
        assert_eq!(scan.routes[0].length_m, 400.0);
        let skipped: Vec<String> = scan
            .skipped
            .iter()
            .map(|s| s.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            skipped,
            ["off-road.ocwroute", "torn.ocwroute", "folder.ocwroute"]
        );
        assert!(
            scan.skipped[0].why.starts_with("not on these roads"),
            "{:?}",
            scan.skipped
        );
        assert!(
            scan.skipped[1].why.starts_with("not a route"),
            "{:?}",
            scan.skipped
        );
        assert!(
            scan.skipped[2].why.starts_with("cannot be read"),
            "{:?}",
            scan.skipped
        );
        // The same folder twice (e.g. a package kept in the data dir): once.
        let once = [(data.clone(), catalog::RouteSource::DataDir)];
        let twice = [
            once[0].clone(),
            (data.join("."), catalog::RouteSource::DataDir),
        ];
        assert_eq!(
            catalog::scan_user_routes(&twice, "Example Land", Some(&*net)),
            catalog::scan_user_routes(&once, "Example Land", Some(&*net))
        );

        // The game's lists read both folders for the loaded package.
        let (mut app, _) = app("q19");
        app.world_mut().resource_mut::<CurrentRide>().world = Some(CurrentWorld {
            spec: file.display().to_string(),
            file: Some(file.clone()),
            name: "Example Land".into(),
            routes: vec![world::RouteInfo {
                name: "Valley".into(),
                length_m: 400.0,
                climb_m: None,
            }],
            net: Some(net),
            projection: ocw_world::geo::Projection::local(47.1, 9.5),
            details: world::WorldDetails::default(),
        });
        refresh_catalog(app.world_mut());
        let c = &app.world().resource::<RideCatalog>().0;
        let ada = c
            .user_routes
            .iter()
            .find(|r| r.name == "Ada's loop")
            .expect("the studio's route is listed");
        assert_eq!(ada.source, catalog::RouteSource::NextToPackage);
        let rows = pages::rows(crate::settings::pages::Page::Routes, c);
        let labels: Vec<String> = rows.iter().map(crate::menu::model::row_label).collect();
        assert_eq!(
            labels[0], "Valley:  0.4 km",
            "the package's own first: {labels:?}"
        );
        assert!(
            labels.contains(&"Ada's loop:  0.4 km, yours".to_string()),
            "{labels:?}"
        );
        assert!(
            labels
                .iter()
                .any(|l| l.starts_with("torn.ocwroute:  skipped")),
            "{labels:?}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }
    /// Spec 3.2.4a end to end through the desktop's glue, in a scratch OCW
    /// folder: a ride written from its start and flushed, a crash; the
    /// restart recovers it into `Activities/<name>/<name>.fit` with the
    /// notice and the history entry; a ride that ends normally keeps
    /// `<name>.fit` with its photo in `media/`; a short ride is deleted
    /// with the note.
    #[test]
    fn rides_are_kept_recovered_or_left_out_in_the_ocw_folder() {
        use crate::ride_file::{RideFile, RideNotice};
        let home = std::env::temp_dir().join(format!("ocw-home-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let dirs = ocw_worldstore::home::UserDirs::at(&home, ocw_worldstore::home::Source::Env);
        let acts = dirs.activities.clone();
        let start = |rides: &std::path::Path| {
            let mut app = app_with(
                rides,
                Some(crate::activities::ActivitiesFolder {
                    dir: acts.clone(),
                    label: "OCW/Activities".into(),
                }),
            );
            assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
            app.update();
            app
        };
        // Rides `secs` s at `speed` m/s from now on, as the recording
        // systems do (the samples, the file followed every 0.5 s).
        let ride = |app: &mut App, secs: u32, speed: f64| {
            let w = app.world_mut();
            let base = crate::recording::game_now(w) + 1.0;
            let unix = crate::recording::unix_now();
            let track = Route::test_loop();
            for i in 0..=secs * 2 {
                let t = f64::from(i) * 0.5;
                w.resource_mut::<Recording>().recorder.observe(
                    &track,
                    None,
                    crate::recording::Sample {
                        game_s: base + t,
                        distance: speed * t,
                        speed,
                        power_w: 200.0,
                        ..Default::default()
                    },
                    unix,
                );
                crate::recording::follow_file_at(w, base + t);
            }
            w.resource::<RideFile>().target().cloned().expect("a file")
        };
        let said = |app: &mut App| {
            let mut out: Vec<String> = Vec::new();
            let mut n = app.world_mut().resource_mut::<RideNotice>();
            let mut t = 1.0e6;
            while let Some(m) = n.message(t) {
                if out.last().map(String::as_str) != Some(m) {
                    out.push(m.to_string());
                }
                t += 1.0;
            }
            out
        };
        let in_history = |app: &App, rel: &str| {
            app.world()
                .resource::<ocw_ui::history::TrainingHistory>()
                .history
                .rides
                .iter()
                .any(|r| r.fit.as_deref() == Some(rel))
        };

        // 1. A ride of 6 min, flushed every minute, then the crash.
        let mut app = start(&dirs.rides());
        let crashed = ride(&mut app, 6 * 60 + 10, 8.0);
        assert!(crashed.own_folder && crashed.folder.parent() == Some(acts.as_path()));
        assert!(crashed.part().is_file() && !crashed.fit().exists());
        drop(app);
        std::fs::File::options()
            .write(true)
            .open(crashed.part())
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(900))
            .unwrap();

        // 2. The restart recovers it: the file, the notice, the history.
        let mut app = start(&dirs.rides());
        assert!(crashed.fit().is_file() && !crashed.part().exists());
        let bytes = std::fs::read(crashed.fit()).unwrap();
        assert_eq!(ocw_fit::crc16(0, &bytes), 0, "a complete FIT file");
        let notes = said(&mut app);
        assert!(
            notes
                .iter()
                .any(|n| n.starts_with("Recovered an unfinished ride from")
                    && n.ends_with("(6 min).")),
            "{notes:?}"
        );
        let s = &crashed.stem;
        assert!(in_history(&app, &format!("{s}/{s}.fit")));

        // 3. A ride that ends normally, with a photo: `<name>.fit` and its
        // `media/`.
        let kept = ride(&mut app, 150, 8.0);
        assert_ne!(kept.folder, crashed.folder, "a folder of its own");
        let photos = app
            .world()
            .resource::<ocw_render::stamp::PhotoFolder>()
            .clone();
        assert_eq!(photos.dir, kept.folder.join("media"), "the ride's media/");
        let (photo, _) =
            crate::photos::photo_target(Some(&photos), Some(&dirs.rides()), "ride", 1).unwrap();
        std::fs::write(&photo, b"jpg").unwrap();
        save_ride(app.world_mut());
        let s = &kept.stem;
        let mut listing: Vec<String> = std::fs::read_dir(&kept.folder)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        listing.sort();
        assert_eq!(
            listing,
            vec![format!("{s}.fit"), format!("{s}.toml"), "media".to_string()]
        );
        assert!(photo.is_file());
        assert!(in_history(&app, &format!("{s}/{s}.fit")));

        // 4. A short ride: deleted, with the note.
        let short = ride(&mut app, 20, 5.0);
        assert_ne!(short.folder, kept.folder);
        assert!(short.part().is_file());
        save_ride(app.world_mut());
        assert!(!short.folder.exists());
        assert!(
            said(&mut app)
                .iter()
                .any(|n| n == "Short ride – not saved (under 5 min and 1 km)."),
        );
        let n = app
            .world()
            .resource::<ocw_ui::history::TrainingHistory>()
            .history
            .rides
            .len();
        assert_eq!(n, 2, "the recovered and the kept ride");
        drop(app);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A made-up GPX along the made-up strip's road from 4 to 16 km with a
    /// bow 150 m away from it between 8 and 10 km (an off-road part, spec
    /// 2.7 G1 (b)).
    fn bow_gpx(name: &str) -> String {
        let frame = ocw_worldstore::stream::made_up::frame();
        let road = ocw_worldstore::stream::made_up::ROAD_Z;
        let mut s = format!(
            "<?xml version=\"1.0\"?>\n<gpx version=\"1.1\" creator=\"Made-up watch\"><trk><name>{name}</name><trkseg>\n"
        );
        let mut x = 4000.0;
        while x <= 16_000.0 {
            let away = if x < 8000.0 || x > 10_000.0 {
                2.0
            } else if x < 8100.0 {
                2.0 + (x - 8000.0) * 1.48
            } else if x > 9900.0 {
                2.0 + (10_000.0 - x) * 1.48
            } else {
                150.0
            };
            let (lat, lon) = frame.unproject([x, road + away]);
            s.push_str(&format!(
                "<trkpt lat=\"{lat:.7}\" lon=\"{lon:.7}\"><ele>{:.1}</ele></trkpt>\n",
                420.0 + x * 0.01
            ));
            x += 20.0;
        }
        s.push_str("</trkseg></trk></gpx>\n");
        s
    }

    /// A ride on the made-up strip's grid (spec 2.7 *GPX routes for hosted
    /// rides*): the app `app` rides it in free ride; returns the grid spec.
    fn ride_strip_grid(app: &mut App, dir: &std::path::Path) -> String {
        use ocw_worldstore::stream::made_up;
        let (index, _) = made_up::write_grid(dir, "2026.12.15", 4000.0, 100);
        let spec = format!("{}#32N", index.display());
        run(app, &format!("ride.switch --world \"{spec}\" --free-ride"));
        assert!(
            update_until(app, |w| w
                .get_resource::<crate::worlds::WorldInfo>()
                .is_some_and(|i| i.grid.is_some())
                && w.resource::<Loading>().0.is_none()
                && client(w).rider_id().is_some()),
            "{}",
            app.world().resource::<ConsoleState>().log().join("\n")
        );
        spec
    }

    /// Imports `file` through Host a ride → route → *Import GPX …* and
    /// waits for the preview (spec 2.7 stage 2).
    fn import_for_hosting(app: &mut App, file: &std::path::Path) {
        let log = run(app, &format!("host.gpx import \"{}\"", file.display()));
        assert!(log.contains("in the background"), "{log}");
        assert!(
            update_until(app, |w| matches!(
                w.resource::<ocw_ui::gpx_host::GpxHostMenu>().0,
                ocw_client::gpx_host::GpxHostState::Ready(_)
            )),
            "{:?}\n{}",
            app.world().resource::<ocw_ui::gpx_host::GpxHostMenu>().0,
            app.world().resource::<ConsoleState>().log().join("\n")
        );
    }

    /// Starts hosting the plan on a free port; returns the port and the
    /// certificate's fingerprint.
    fn start_hosting(app: &mut App) -> (u16, String) {
        run(app, "host.plan bots 0");
        let port = std::net::UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let log = run(app, &format!("host start --port {port}"));
        assert!(log.contains("hosting: loading"), "{log}");
        assert!(
            update_until(app, |w| w.contains_resource::<host::Hosting>()
                && w.resource::<Loading>().0.is_none()
                && client(w).rider_id().is_some()),
            "{}",
            app.world().resource::<ConsoleState>().log().join("\n")
        );
        let fp = app.world().resource::<host::Hosting>().fingerprint.clone();
        (port, fp)
    }

    /// Spec 2.7 *GPX routes for hosted rides*, stage 2, at the app layer
    /// (11.4.3): on a streamed grid world, Host a ride's route page offers
    /// *Import GPX …*; without a file dialog (test runs) the console opens
    /// with the import line; the import runs in the background – the frames
    /// keep coming while it is held – and ends in the preview: the route
    /// with its off-road part marked on the map, the report, the rows; the
    /// name is changed; *Host this route* saves it into the user's routes
    /// (listed in the host's route list) and chooses it; hosting rides it
    /// and a rider who joins gets its full text with the `track` step and
    /// the world line, without the kept GPX's line, and the link names the
    /// route, not the file.
    #[test]
    fn hosts_a_gpx_route_imported_in_the_background_with_its_off_road_part() {
        use ocw_client::gpx_host::GpxHostState;
        use ocw_client::menu::pages::{Activate, Page};
        use ocw_server::net::{ClientOptions, NetClient, ServerTrust};
        use std::sync::atomic::{AtomicBool, Ordering};
        let (mut app, rides) = app("host-gpx");
        let routes = rides.join("routes");
        app.insert_resource(RoutesDirFor(routes.clone()));
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        let spec = ride_strip_grid(&mut app, &rides.join("grid"));
        // 1. Host a ride → route: Import GPX … on the grid.
        refresh_catalog(app.world_mut());
        let worlds = host::host_worlds(app.world_mut());
        let n = worlds
            .iter()
            .position(|w| w.spec.as_deref() == Some(spec.as_str()))
            .unwrap_or_else(|| panic!("{spec} not in {worlds:?}"));
        run(&mut app, &format!("host.plan world {n}"));
        let rows = host::rows(app.world(), Page::HostRoute).unwrap();
        let import = rows
            .iter()
            .find(|r| r.label == ocw_client::host::IMPORT_GPX_ROW)
            .expect("the Import GPX row");
        assert_eq!(
            import.confirm,
            Some(Activate::RunOpen("host.gpx pick".into(), Page::HostGpx))
        );
        let log = run(&mut app, "host.gpx pick");
        assert!(log.contains("type the GPX file's path"), "{log}");
        assert_eq!(
            app.world().resource::<ConsoleState>().input(),
            "host.gpx import "
        );
        // 2. The import runs in the background: held, the frames go on.
        let hold = std::sync::Arc::new(AtomicBool::new(true));
        app.insert_resource(gpx_host::GpxImportHold(hold.clone()));
        let file = rides.join("ada-bow.gpx");
        std::fs::write(&file, bow_gpx("Ada's bow")).unwrap();
        let log = run(&mut app, &format!("host.gpx import \"{}\"", file.display()));
        assert!(
            log.contains("importing ada-bow.gpx in the background"),
            "{log}"
        );
        // 20 frames while the import is held, none of them waiting for
        // it (a count, not frames per wall time: a loaded merge machine
        // made 19 in 400 ms, 2026-12-20).
        for _ in 0..20 {
            let t = Instant::now();
            app.update();
            assert!(t.elapsed() < Duration::from_secs(1), "a frame waited");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(
            app.world().resource::<ocw_ui::gpx_host::GpxHostMenu>().0,
            GpxHostState::Importing { .. }
        ));
        let rows = ocw_ui::gpx_host::rows(app.world());
        assert!(
            rows[0].label.starts_with("Importing ada-bow.gpx"),
            "{rows:?}"
        );
        hold.store(false, Ordering::Relaxed);
        assert!(
            update_until(&mut app, |w| matches!(
                w.resource::<ocw_ui::gpx_host::GpxHostMenu>().0,
                GpxHostState::Ready(_)
            )),
            "{:?}",
            app.world().resource::<ocw_ui::gpx_host::GpxHostMenu>().0
        );
        // 3. The preview: the map with the off-road part, the report, rows.
        let map = ocw_ui::gpx_host::map(app.world()).expect("the preview map");
        assert!(map.offroad.iter().any(|o| *o), "an off-road part marked");
        assert!(map.offroad.iter().any(|o| !*o), "and the roads");
        let text = ocw_ui::gpx_host::text(app.world()).join("\n");
        assert!(text.contains("1 off-road part ("), "{text}");
        assert!(text.contains(") in orange."), "{text}");
        assert!(text.contains("of 7 map blocks fetched"), "{text}");
        assert!(text.contains("% on roads;"), "{text}");
        let labels: Vec<String> = ocw_ui::gpx_host::rows(app.world())
            .iter()
            .map(|r| r.label.clone())
            .collect();
        assert_eq!(labels, ["Name", "Trim near home", "Host this route"]);
        run(&mut app, "host.gpx name Ada's bow ride");
        let rows = ocw_ui::gpx_host::rows(app.world());
        assert_eq!(rows[0].value.as_deref(), Some("Ada's bow ride"));
        // 4. Host this route: saved, listed, chosen.
        let log = run(&mut app, "host.gpx host");
        assert!(log.contains("host route: Ada's bow ride"), "{log}");
        let saved = routes.join("Ada_s_bow_ride.ocw-graph-route");
        assert!(saved.is_file(), "{log}");
        assert!(routes.join("Ada_s_bow_ride.source.gpx").is_file());
        let plan = app.world().resource::<host::HostPlanState>().0.clone();
        assert_eq!(plan.route_label(), "Ada's bow ride");
        assert_eq!(
            plan.route.as_deref(),
            Some(saved.display().to_string().as_str())
        );
        let route_rows = host::rows(app.world(), Page::HostRoute).unwrap();
        assert!(
            route_rows
                .iter()
                .any(|r| r.label == "Ada's bow ride"
                    && r.value.as_deref() == Some("chosen, your GPX")),
            "{route_rows:?}"
        );
        assert!(
            app.world()
                .resource::<RideCatalog>()
                .0
                .user_routes
                .iter()
                .any(|r| r.name == "Ada's bow ride"),
            "the host's own route list has it"
        );
        // 5. Hosting rides it; a rider who joins gets its full text.
        let (port, fp) = start_hosting(&mut app);
        assert!(matches!(
            &app.world().resource::<CurrentRide>().choice,
            RideChoice::World { mode: WorldMode::Route(r), .. } if *r == saved.display().to_string()
        ));
        let links = app.world().resource::<host::Hosting>().links.clone();
        let link = ocw_protocol::join::JoinLink::parse(&links[0]).unwrap();
        assert_eq!(link.route.as_deref(), Some("Ada's bow ride"), "{links:?}");
        let trust = ServerTrust::Pinned(ocw_server::net::tls::parse_fingerprint(&fp).unwrap());
        let addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        let guest =
            NetClient::connect(addr, "localhost", &trust, ClientOptions::default()).unwrap();
        guest.send(ocw_client::join::probe_hello(
            &crate::client::ClientCore::new(
                Route::test_loop(),
                "Guest Bea".to_string(),
                ocw_core::RiderProfile::default(),
            )
            .hello(),
        ));
        let welcome = std::sync::Mutex::new(None);
        assert!(update_until(&mut app, |_| {
            for bytes in guest.receive() {
                if let Ok(ocw_protocol::v1::server_message::Msg::Welcome(w)) =
                    ocw_protocol::decode_server(&bytes)
                {
                    *welcome.lock().unwrap() = Some(w);
                }
            }
            welcome.lock().unwrap().is_some()
        }));
        let w = welcome.into_inner().unwrap().unwrap();
        assert_eq!(w.graph_route, "Ada's bow ride");
        let text = &w.graph_route_text;
        assert!(text.contains("\ntrack "), "{text}");
        assert!(text.contains("# gpx-world grid/32n/"), "{text}");
        assert!(!text.contains("# gpx-source"), "{text}");
        let (r, _) = ocw_world::GraphRoute::parse(text).unwrap();
        assert!(r.has_tracks());
        run(&mut app, "host stop");
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// A made-up GPX along the made-up strip's road from 4 to 16 km that
    /// leaves the built world between 8 and 10 km – a bow 2.6 km off the
    /// strip, where no tile is built – and comes back (spec 4.7.5 Q5).
    pub(crate) fn gap_gpx(name: &str) -> String {
        let frame = ocw_worldstore::stream::made_up::frame();
        let road = ocw_worldstore::stream::made_up::ROAD_Z;
        let mut s = format!(
            "<?xml version=\"1.0\"?>\n<gpx version=\"1.1\" creator=\"Made-up watch\"><trk><name>{name}</name><trkseg>\n"
        );
        let mut x = 4000.0;
        while x <= 16_000.0 {
            let away = if x < 8000.0 || x > 10_000.0 {
                2.0
            } else if x < 8200.0 {
                2.0 + (x - 8000.0) * 13.0
            } else if x > 9800.0 {
                2.0 + (10_000.0 - x) * 13.0
            } else {
                2600.0
            };
            let (lat, lon) = frame.unproject([x, road + away]);
            s.push_str(&format!(
                "<trkpt lat=\"{lat:.7}\" lon=\"{lon:.7}\"><ele>{:.1}</ele></trkpt>\n",
                420.0 + x * 0.01
            ));
            x += 20.0;
        }
        s.push_str("</trkseg></trk></gpx>\n");
        s
    }

    /// Spec 4.7.5 Q5 (c) at the app layer: a GPX for a hosted ride that
    /// leaves the built world and comes back – the host is asked on the
    /// preview (*After a gap*: ride on, end at the gap, part 1, part 2),
    /// each answer imports again and the route follows it; the chosen part
    /// is saved with its answer, hosted, and the server rides it: a rider
    /// who joins gets that route, starting where the track comes back.
    #[test]
    fn the_host_is_asked_what_a_gpx_with_a_gap_rides_and_the_server_follows() {
        use ocw_client::gpx_host::GpxHostState;
        use ocw_client::menu::pages::Activate;
        use ocw_server::net::{ClientOptions, NetClient, ServerTrust};
        use ocw_world::gpx_import::GapChoice;
        let (mut app, rides) = app("host-gpx-gap");
        app_routes(&mut app, &rides.join("routes"));
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        ride_strip_grid(&mut app, &rides.join("grid"));
        let file = rides.join("ada-gap.gpx");
        std::fs::write(&file, gap_gpx("Ada's gap ride")).unwrap();
        import_for_hosting(&mut app, &file);
        let frame = ocw_worldstore::stream::made_up::frame();
        // The matched route's first and last x (package metres) and length.
        let route_of = |app: &App| {
            let r = app.world().resource::<gpx_host::GpxReady>();
            let first = r.import.import.preview.first().copied().unwrap();
            let last = r.import.import.preview.last().copied().unwrap();
            let x = |(lat, lon): (f64, f64)| frame.project(lat, lon)[0];
            (x(first), x(last), r.import.import.length_m())
        };
        let ready = |app: &mut App| {
            assert!(
                update_until(app, |w| matches!(
                    w.resource::<ocw_ui::gpx_host::GpxHostMenu>().0,
                    GpxHostState::Ready(_)
                )),
                "{:?}",
                app.world().resource::<ocw_ui::gpx_host::GpxHostMenu>().0
            );
        };
        // 1. The question: the row, ride on by default; the note says what
        // it does.
        let text = ocw_ui::gpx_host::text(app.world()).join("\n");
        assert!(
            text.contains(" not built yet between its parts are ridden on the built roads."),
            "{text}"
        );
        let rows = ocw_ui::gpx_host::rows(app.world());
        let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            ["Name", "Trim near home", "After a gap", "Host this route"]
        );
        assert_eq!(rows[2].value.as_deref(), Some("ride on"));
        let (a, b, len) = route_of(&app);
        assert!(a < 4300.0 && b > 15_700.0, "ride on: {a} – {b}");
        assert!((len - 12_000.0).abs() < 400.0, "{len}");
        // 2. Enter on the row: end at the gap.
        let Some(Activate::Command(line)) = rows[2].confirm.clone() else {
            panic!("{:?}", rows[2])
        };
        assert_eq!(line, "host.gpx gap end");
        let log = run(&mut app, &line);
        assert!(
            log.contains("after a gap: end at the gap; importing again"),
            "{log}"
        );
        ready(&mut app);
        let (a, b, _) = route_of(&app);
        assert!(
            a < 4300.0 && (7700.0..8300.0).contains(&b),
            "end: {a} – {b}"
        );
        let text = ocw_ui::gpx_host::text(app.world()).join("\n");
        assert!(
            text.contains("The route ends where the track first leaves the built world, after "),
            "{text}"
        );
        assert_eq!(
            ocw_ui::gpx_host::rows(app.world())[2].value.as_deref(),
            Some("end at the gap")
        );
        // 3. Only the part after the gap.
        let log = run(&mut app, "host.gpx gap part 2");
        assert!(log.contains("part 2 of 2"), "{log}");
        ready(&mut app);
        let (a, b, len) = route_of(&app);
        assert!(
            (9700.0..10_300.0).contains(&a) && b > 15_700.0,
            "part 2: {a} – {b}"
        );
        let text = ocw_ui::gpx_host::text(app.world()).join("\n");
        assert!(text.contains("Only part 2 of 2 is ridden."), "{text}");
        assert!(
            ocw_ui::gpx_host::rows(app.world())[2]
                .value
                .as_deref()
                .is_some_and(|v| v.starts_with("part 2 of 2: ")),
        );
        assert!(run(&mut app, "host.gpx gap part 3").contains("2 parts"));
        // 4. Hosted: saved with its answer; the server rides that part.
        let log = run(&mut app, "host.gpx host");
        assert!(log.contains("host route: Ada's gap ride"), "{log}");
        let saved = rides.join("routes").join("Ada_s_gap_ride.ocw-graph-route");
        let file_text = std::fs::read_to_string(&saved).unwrap();
        assert!(file_text.contains("\n# gpx-gap part 2\n"), "{file_text}");
        assert_eq!(
            ocw_world::gpx_import::RouteOrigin::read(&file_text).map(|o| o.gap),
            Some(GapChoice::Part(1))
        );
        let (port, fp) = start_hosting(&mut app);
        let hosted = client(app.world())
            .route_plan()
            .cloned()
            .expect("a route ride");
        assert!(
            (hosted.length_m() - len).abs() < 50.0,
            "{} vs {len}",
            hosted.length_m()
        );
        let trust = ServerTrust::Pinned(ocw_server::net::tls::parse_fingerprint(&fp).unwrap());
        let addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        let guest =
            NetClient::connect(addr, "localhost", &trust, ClientOptions::default()).unwrap();
        guest.send(ocw_client::join::probe_hello(
            &crate::client::ClientCore::new(
                Route::test_loop(),
                "Guest Cleo".to_string(),
                ocw_core::RiderProfile::default(),
            )
            .hello(),
        ));
        let welcome = std::sync::Mutex::new(None);
        assert!(update_until(&mut app, |_| {
            for bytes in guest.receive() {
                if let Ok(ocw_protocol::v1::server_message::Msg::Welcome(w)) =
                    ocw_protocol::decode_server(&bytes)
                {
                    *welcome.lock().unwrap() = Some(w);
                }
            }
            welcome.lock().unwrap().is_some()
        }));
        let w = welcome.into_inner().unwrap().unwrap();
        assert_eq!(w.graph_route, "Ada's gap ride");
        let (shared, _) = ocw_world::GraphRoute::parse(&w.graph_route_text).unwrap();
        let (mine, _) = ocw_world::GraphRoute::parse(&file_text).unwrap();
        assert_eq!(shared.steps, mine.steps, "the joiner rides the chosen part");
        run(&mut app, "host stop");
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// Spec 2.7 G1 (b) and G5 (b) from the joiner's side, at the app layer:
    /// a second app riding the same grid joins the host's GPX route over the
    /// real network path – it rides the host's route with its off-road part
    /// (its client's plan has the `track` step); after the ride (the host
    /// stopped) Navi → Routes still offers *Save this route*, which saves
    /// it into the joiner's routes with the world line, without a GPX (the
    /// joiner has none).
    #[test]
    fn a_joiner_rides_the_hosts_gpx_route_off_road_and_saves_it_after_the_ride() {
        use ocw_client::menu::pages::Page;
        let (mut host_app, rides) = app("gpx-host-side");
        app_routes(&mut host_app, &rides.join("routes"));
        assert!(update_until(&mut host_app, |w| client(w)
            .rider_id()
            .is_some()));
        let spec = ride_strip_grid(&mut host_app, &rides.join("grid"));
        let file = rides.join("bea-bow.gpx");
        std::fs::write(&file, bow_gpx("Bea's bow")).unwrap();
        import_for_hosting(&mut host_app, &file);
        let log = run(&mut host_app, "host.gpx host");
        assert!(log.contains("host route: Bea's bow"), "{log}");
        let (port, fp) = start_hosting(&mut host_app);
        // The joiner rides the same grid, then joins by the link.
        let (mut joiner, jrides) = app("gpx-joiner-side");
        let jroutes = jrides.join("routes");
        app_routes(&mut joiner, &jroutes);
        assert!(update_until(&mut joiner, |w| client(w)
            .rider_id()
            .is_some()));
        let jspec = ride_strip_grid(&mut joiner, &rides.join("grid"));
        assert_eq!(jspec, spec);
        let log = run(
            &mut joiner,
            &format!("join \"ocw://127.0.0.1:{port}?cert={fp}\""),
        );
        let joined_dir = jroutes.join("joined");
        assert!(
            update_until(&mut joiner, |w| {
                w.resource::<Args>().server.is_some()
                    && w.resource::<Loading>().0.is_none()
                    && client(w).rider_id().is_some()
                    && matches!(
                        &w.resource::<CurrentRide>().choice,
                        RideChoice::World { mode: WorldMode::Route(r), .. }
                            if std::path::Path::new(r).parent() == Some(joined_dir.as_path())
                    )
                    && client(w).route_plan().is_some_and(|p| !p.tracks.is_empty())
            }),
            "{log}\n{}",
            joiner.world().resource::<ConsoleState>().log().join("\n")
        );
        // The ride ends: the host stops.
        run(&mut host_app, "host stop");
        for _ in 0..20 {
            joiner.update();
        }
        refresh_catalog(joiner.world_mut());
        let rows =
            crate::ride::pages::rows(Page::Routes, &joiner.world().resource::<RideCatalog>().0);
        assert_eq!(
            rows[0].label,
            crate::ride::pages::SAVE_ROUTE_ROW,
            "{rows:?}"
        );
        assert_eq!(rows[0].value.as_deref(), Some("Bea's bow"));
        let log = run(&mut joiner, "ride.save-route");
        assert!(log.contains("saved the ride's route Bea's bow"), "{log}");
        let saved = jroutes.join("Bea_s_bow.ocw-graph-route");
        let text = std::fs::read_to_string(&saved).unwrap();
        assert!(text.contains("\ntrack "), "{text}");
        assert!(text.contains("# gpx-world grid/32n/"), "{text}");
        assert!(!text.contains("# gpx-source"), "{text}");
        assert!(
            !jroutes.join("Bea_s_bow.source.gpx").exists(),
            "no GPX: the joiner has none"
        );
        refresh_catalog(joiner.world_mut());
        let rows =
            crate::ride::pages::rows(Page::Routes, &joiner.world().resource::<RideCatalog>().0);
        assert_eq!(rows[0].label, "Route saved");
        let _ = std::fs::remove_dir_all(&rides);
        let _ = std::fs::remove_dir_all(&jrides);
    }

    fn app_routes(app: &mut App, dir: &std::path::Path) {
        app.insert_resource(RoutesDirFor(dir.to_path_buf()));
    }

    /// A made-up GPX along the made-up Liechtenstein strip's road (spec
    /// 2.7 *GPX routes for hosted rides*) from `a_km` to `b_km`, with the
    /// times and heart rate a watch writes.
    fn strip_gpx(name: &str, a_km: f64, b_km: f64) -> String {
        let frame = ocw_worldstore::stream::made_up::frame();
        let n = ((b_km - a_km) * 50.0).ceil() as usize;
        let mut s = format!(
            "<?xml version=\"1.0\"?>\n<gpx version=\"1.1\" creator=\"Made-up watch\"><trk><name>{name}</name><trkseg>\n"
        );
        for i in 0..=n {
            let x = (a_km + (b_km - a_km) * i as f64 / n as f64) * 1000.0;
            let (lat, lon) = frame.unproject([x, ocw_worldstore::stream::made_up::ROAD_Z + 2.0]);
            s.push_str(&format!(
                "<trkpt lat=\"{lat:.7}\" lon=\"{lon:.7}\"><ele>{:.1}</ele><time>2026-12-15T09:{:02}:{:02}Z</time><extensions><hr>138</hr></extensions></trkpt>\n",
                420.0 + x * 0.01,
                (i / 60) % 60,
                i % 60
            ));
        }
        s.push_str("</trkseg></trk></gpx>\n");
        s
    }

    /// Spec 2.7 *GPX routes for hosted rides*, stage 1, at the app layer:
    /// riding a streamed grid world (the made-up Liechtenstein strip, four
    /// graph blocks), `ride.import-gpx` matches a GPX across three of them
    /// onto only those blocks, cuts what leaves the world, saves the route
    /// with the stripped GPX beside it (no times, no heart rate) and the
    /// world version it was matched on; `--ride` rides it on the grid.
    #[test]
    fn gpx_import_on_a_streamed_grid_world_in_the_app() {
        use ocw_worldstore::stream::made_up;
        let (mut app, rides) = app("gpx-grid");
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        let (index, zone) = made_up::write_grid(&rides.join("grid"), "2026.12.15", 4000.0, 100);
        assert_eq!(zone.blocks.len(), 7);
        let spec = format!("{}#32N", index.display());
        let log_of = |app: &App| app.world().resource::<ConsoleState>().log().join("\n");
        run(
            &mut app,
            &format!("ride.switch --world \"{spec}\" --free-ride"),
        );
        assert!(
            update_until(&mut app, |w| w
                .get_resource::<crate::worlds::WorldInfo>()
                .is_some_and(|i| i.grid.is_some())
                && client(w).rider_id().is_some()),
            "{}",
            log_of(&app)
        );
        let file = rides.join("bea-strip.gpx");
        std::fs::write(&file, strip_gpx("Bea's strip ride", 4.0, 40.0)).unwrap();
        let dir = rides.join("routes");
        let log = run(
            &mut app,
            &format!(
                "ride.import-gpx \"{}\" --into \"{}\"",
                file.display(),
                dir.display()
            ),
        );
        assert!(log.contains("5 of 7 map blocks fetched"), "{log}");
        assert!(log.contains("Bea's strip ride: 36.0"), "{log}");
        assert!(log.contains("m climbing, 100 % on the roads"), "{log}");
        let route = dir.join("Bea_s_strip_ride.ocw-graph-route");
        let kept = dir.join("Bea_s_strip_ride.source.gpx");
        assert!(log.contains("Bea_s_strip_ride.source.gpx"), "{log}");
        let text = std::fs::read_to_string(&route).unwrap();
        let o = ocw_world::gpx_import::RouteOrigin::read(&text).unwrap();
        assert_eq!(o.version, "2026.12.15");
        assert_eq!(o.world, "grid/32n/liechtenstein-made-up-strip");
        let gpx = std::fs::read_to_string(&kept).unwrap();
        assert!(!gpx.contains("<time>") && !gpx.contains("hr>") && !gpx.contains("watch"));
        // Read as a route of this world (the package line: the zone's name).
        let scan = catalog::scan_user_routes(
            &[(dir.clone(), catalog::RouteSource::DataDir)],
            made_up::NAME,
            None,
        );
        assert_eq!(scan.routes.len(), 1, "{scan:?}");
        // Leaving the world: cut where it leaves, the report says where.
        let far = rides.join("ada-far.gpx");
        std::fs::write(&far, strip_gpx("Ada's long way east", 40.0, 70.0)).unwrap();
        let log = run(
            &mut app,
            &format!(
                "ride.import-gpx \"{}\" --into \"{}\"",
                far.display(),
                dir.display()
            ),
        );
        assert!(
            log.contains("leaves the built world after 9.9 km near Madeupberg; the last 20 km are not built yet"),
            "{log}"
        );
        // --ride: the route is ridden on the grid.
        let log = run(
            &mut app,
            &format!(
                "ride.import-gpx \"{}\" --into \"{}\" --name \"Bea's ridden strip\" --ride",
                file.display(),
                rides.join("routes-ride").display()
            ),
        );
        assert!(log.contains("route Bea_s_ridden_strip"), "{log}");
        assert!(
            update_until(&mut app, |w| {
                w.resource::<Loading>().0.is_none()
                    && client(w).rider_id().is_some()
                    && w.resource::<CurrentRide>()
                        .choice
                        .to_line()
                        .contains("Bea_s_ridden_strip.ocw-graph-route")
            }),
            "{}",
            log_of(&app)
        );
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// Spec 2.7 G6 (a) in the route catalog: a route imported on a grid's
    /// version is matched again from its kept GPX when the world now loaded
    /// is a new version whose road was rebuilt, its file rewritten with the
    /// new version; the same version leaves it untouched.
    #[test]
    fn the_route_catalog_matches_an_imported_route_again_on_a_new_version() {
        use ocw_worldstore::stream::made_up;
        let tmp = std::env::temp_dir().join(format!("ocw-gpx-rematch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let (index, _) = made_up::write_grid(&tmp.join("grid"), "2026.12.15", 4000.0, 100);
        let (got, _) = crate::world_stream::import_gpx_on_grids(
            &Args::parse_from([
                "ocw-desktop",
                "--world-cache",
                tmp.join("cache").to_str().unwrap(),
            ]),
            &[format!("{}#32N", index.display())],
            &strip_gpx("Ada's rebuilt road", 5.0, 21.0),
            &Default::default(),
            &mut |_| {},
        )
        .unwrap();
        let dir = tmp.join("routes");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ada.source.gpx"), &got.import.kept_gpx).unwrap();
        let route = dir.join("ada.ocw-graph-route");
        std::fs::write(&route, got.route_file_text("ada.source.gpx", true)).unwrap();
        let dirs = [(dir.clone(), catalog::RouteSource::DataDir)];
        let proj = ocw_world::geo::Projection::Utm(made_up::frame());
        // The same version: untouched.
        let old_net = made_up::network(4000.0, 100);
        let before = std::fs::read_to_string(&route).unwrap();
        let same = catalog::Rematch {
            version: Some("2026.12.15"),
            projection: proj,
        };
        let scan =
            catalog::scan_user_routes_with(&dirs, made_up::NAME, Some(&old_net), Some(&same));
        assert_eq!(scan.routes.len(), 1, "{scan:?}");
        assert_eq!(std::fs::read_to_string(&route).unwrap(), before);
        // The new version (the road rebuilt, other edge ids): matched again.
        let new_net = made_up::network(3000.0, 9000);
        let newer = catalog::Rematch {
            version: Some("2026.12.20"),
            projection: proj,
        };
        let scan =
            catalog::scan_user_routes_with(&dirs, made_up::NAME, Some(&new_net), Some(&newer));
        assert_eq!(scan.routes.len(), 1, "{scan:?}");
        assert!(scan.skipped.is_empty(), "{scan:?}");
        assert!(
            (scan.routes[0].length_m - 16_000.0).abs() < 150.0,
            "{scan:?}"
        );
        let text = std::fs::read_to_string(&route).unwrap();
        let o = ocw_world::gpx_import::RouteOrigin::read(&text).unwrap();
        assert_eq!(
            (o.version.as_str(), o.fingerprint),
            ("2026.12.20", new_net.fingerprint())
        );
        let plan = setup::read_graph_route(&route, &new_net, made_up::NAME).unwrap();
        assert!((plan.length_m() - 16_000.0).abs() < 150.0);
        // Without its GPX it cannot be matched again: skipped with a note.
        std::fs::write(&route, before).unwrap();
        std::fs::remove_file(dir.join("ada.source.gpx")).unwrap();
        let scan =
            catalog::scan_user_routes_with(&dirs, made_up::NAME, Some(&new_net), Some(&newer));
        assert!(scan.routes.is_empty());
        assert!(scan.skipped[0].why.contains("cannot be read"), "{scan:?}");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The server's site of the streamed-world tests: its earth has one
    /// block.
    fn streamed_site() -> Vec<(String, Vec<u8>)> {
        Site::earth(&[Region::new("Black Forest", &["32N/400/5360/16"])]).files
    }

    /// [`streamed_site`] with the block around 48.88 N, 8.37 E.
    fn streamed_site_bf() -> Vec<(String, Vec<u8>)> {
        site_bf().files
    }

    fn site_bf() -> Site {
        Site::earth(&[Region::new("Black Forest", &["32N/448/5408/16"])])
    }

    /// Spec 3.2.1 *Start point on the globe* at the menu layer (11.4.3
    /// T4): Change world shows the globe beside it (start points, not
    /// regions); a point picked in the server's zone gives *Start point*
    /// and *Ride from here*, which asks and then switches to a free ride
    /// from that point (`ride.switch --world …#LAT,LON --free-ride`); a point
    /// outside is *Not built yet* with nothing to ride; Tab gives the
    /// globe the keys and its hint says so; focusing a world's row flies
    /// the globe to it.
    #[test]
    fn change_world_picks_a_start_point_on_the_globe_and_rides_from_it() {
        use ocw_client::menu::streamed::{NOT_BUILT, RIDE_FROM_HERE, START_POINT};
        use ocw_ui::globe::{GlobePurpose, GlobeView};
        let (mut app, rides) = app("streamed-pick");
        app.insert_resource(ocw_ui::world_list::memory_source(
            "https://files.invalid/worlds/catalogue.json",
            streamed_site_bf(),
            streamed::open_for_tests,
        ));
        run(&mut app, "menu worlds");
        assert!(update_until(&mut app, list_loaded));
        let v = app.world().resource::<GlobeView>().clone();
        assert!(v.shown, "the globe beside Change world");
        assert_eq!(v.purpose, GlobePurpose::StartPoint);
        // Outside: Paris.
        let said = run(&mut app, "world.pick 48.86 2.35");
        assert!(said.contains("Not built yet"), "{said}");
        app.update();
        let items = menu_items(&app);
        assert!(items.iter().any(|i| i.starts_with(NOT_BUILT)), "{items:?}");
        assert!(
            !items.iter().any(|i| i.starts_with(RIDE_FROM_HERE)),
            "{items:?}"
        );
        // Inside.
        let said = run(&mut app, "world.pick 48.895 8.414");
        assert!(said.contains("#48.895000,8.414000"), "{said}");
        app.update();
        let items = menu_items(&app);
        assert!(
            items.iter().any(|i| i.starts_with(START_POINT)),
            "{items:?}"
        );
        let at = items
            .iter()
            .position(|i| i.starts_with(RIDE_FROM_HERE))
            .unwrap_or_else(|| panic!("{items:?}"));
        let focus = |app: &App| {
            app.world()
                .resource::<crate::menu::MenuState>()
                .menu
                .focus()
        };
        assert_eq!(focus(&app), at, "the pick's row has the focus");
        menu(&mut app, "select");
        assert_eq!(
            app.world().resource::<crate::menu::MenuState>().menu.page(),
            Some(ocw_client::menu::model::Page::ConfirmSwitch)
        );
        assert_eq!(menu_items(&app)[focus(&app)], "Ride now");
        menu(&mut app, "select");
        app.update();
        assert_eq!(
            app.world().resource::<streamed::Opened>().0,
            [format!(
                "ride.switch --world \"{}#48.895000,8.414000\" --free-ride",
                site_bf().spec()
            )]
        );
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// The map server of 2026-12-21, on its earth: an old package of
    /// Andorra in the catalogue, the earth with Andorra and the Black
    /// Forest.
    fn live_site() -> Site {
        let z = "0".repeat(64);
        let catalogue = format!(
            r#"{{"signed": {{"format": 1, "generated_unix_s": 9, "worlds": [
                {{"id": "europe/andorra", "name": "Andorra", "version": 27,
                  "region": {{"bounds": [42.4276, 1.412368, 42.65717, 1.787481]}},
                  "package": {{"path": "pkg/a.ocwpkg", "size": 1, "sha256": "{z}"}},
                  "manifest": {{"path": "pkg/a.json", "size": 1, "sha256": "{z}"}}}}]}}}}"#
        );
        let andorra = [
            "31N/368/4696/8",
            "31N/376/4696/8",
            "31N/368/4704/8",
            "31N/376/4704/8",
        ];
        let mut site = Site::earth(&[
            Region::new("Black Forest", &["32N/448/5408/16"]),
            Region::new("Andorra", &andorra),
        ]);
        site.files.push((CATALOGUE.into(), catalogue.into_bytes()));
        site
    }

    /// The report of 2026-12-21 (Andorra: "random start"; the Black
    /// Forest: "does nothing") where the rider saw it: a click, a tap and
    /// Enter on the globe pick the point, *Ride from here* takes the
    /// focus, and Enter, Enter start the ride at that point of the earth –
    /// in both regions.
    #[test]
    fn a_pick_by_mouse_touch_or_keys_starts_the_ride_there() {
        use bevy::input::touch::{TouchInput, TouchPhase};
        use ocw_ui::globe::GlobeView;
        let (mut app, rides) = app("live-pick");
        let site = live_site();
        ocw_ui::globe::input_plugin(&mut app);
        app.add_message::<TouchInput>()
            .init_resource::<Touches>()
            .init_resource::<ButtonInput<MouseButton>>()
            .add_systems(PreUpdate, bevy::input::touch::touch_screen_input_system)
            .insert_resource(ocw_ui::world_list::memory_source(
                "https://files.invalid/worlds/catalogue.json",
                site.files.clone(),
                streamed::open_for_tests,
            ));
        let window = app
            .world_mut()
            .spawn((
                Window {
                    resolution: bevy::window::WindowResolution::new(1280, 720),
                    ..default()
                },
                bevy::window::PrimaryWindow,
            ))
            .id();
        let places = [("andorra", 42.5450, 1.5150), ("forest", 48.8800, 8.4000)];
        let mut rode = 0;
        for how in ["mouse", "touch", "tap", "keys"] {
            for (v, lat, lon) in places {
                run(&mut app, "menu worlds");
                assert!(update_until(&mut app, list_loaded));
                // The app moves the globe itself when the page opens.
                for _ in 0..3 {
                    app.update();
                }
                let rect = {
                    let mut g = app.world_mut().resource_mut::<GlobeView>();
                    assert!(g.shown);
                    let c = g.globe.take_over();
                    (c.lat, c.lon, c.altitude_km) = (lat, lon, 12.0);
                    g.rect.expect("placed beside the page")
                };
                app.update();
                let at = Vec2::new(rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
                match how {
                    "mouse" => {
                        app.world_mut()
                            .get_mut::<Window>(window)
                            .unwrap()
                            .set_cursor_position(Some(at));
                        app.world_mut()
                            .resource_mut::<ButtonInput<MouseButton>>()
                            .press(MouseButton::Left);
                        app.update();
                        let mut b = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
                        b.clear();
                        b.release(MouseButton::Left);
                        app.update();
                        app.world_mut()
                            .resource_mut::<ButtonInput<MouseButton>>()
                            .clear();
                    }
                    "touch" => {
                        for phase in [TouchPhase::Started, TouchPhase::Ended] {
                            app.world_mut().write_message(TouchInput {
                                phase,
                                position: at,
                                window,
                                force: None,
                                id: 1,
                            });
                            app.update();
                        }
                    }
                    // Shorter than a frame (a slow device).
                    "tap" => {
                        for phase in [TouchPhase::Started, TouchPhase::Ended] {
                            app.world_mut().write_message(TouchInput {
                                phase,
                                position: at,
                                window,
                                force: None,
                                id: 2,
                            });
                        }
                        app.update();
                    }
                    _ => {
                        for k in [KeyCode::Tab, KeyCode::Enter, KeyCode::Tab] {
                            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                            keys.press(k);
                            app.update();
                            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                            keys.release(k);
                            keys.clear();
                            app.update();
                        }
                    }
                }
                app.update();
                app.update();
                let what = format!("{how} {v}: {:?}", menu_items(&app));
                menu(&mut app, "select");
                assert_eq!(
                    app.world().resource::<crate::menu::MenuState>().menu.page(),
                    Some(ocw_client::menu::model::Page::ConfirmSwitch),
                    "{what}"
                );
                menu(&mut app, "select");
                app.update();
                let opened = app.world().resource::<streamed::Opened>().0.clone();
                rode += 1;
                assert_eq!(opened.len(), rode, "{what}: {opened:?}");
                let line = opened.last().unwrap();
                let start = line
                    .strip_prefix(&format!("ride.switch --world \"{}#", site.spec()))
                    .and_then(|l| l.strip_suffix("\" --free-ride"))
                    .unwrap_or_else(|| panic!("{what}: {line}"));
                let at = crate::parse_lat_lon(start).unwrap();
                let off = ocw_client::menu::places::distance_km(at, (lat, lon));
                assert!(off < 0.1, "{what}: {line}, {off} km off");
            }
        }
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// *Ride from here* that cannot start says why on the screen (it was
    /// a line in the console's log: "does nothing"): while another ride
    /// loads, and from a shared ride when the world does not load.
    #[test]
    fn a_ride_that_cannot_start_says_why_on_the_screen() {
        let (mut app, rides) = app("says-why");
        app.insert_resource(ocw_ui::world_list::memory_source(
            "https://files.invalid/worlds/catalogue.json",
            live_site().files,
            streamed::open,
        ));
        let said = |app: &App| {
            app.world()
                .resource::<RideView>()
                .app_message
                .clone()
                .unwrap_or_default()
        };
        let line = "world.open \"/no/such/world.ocwpkg\" --start 1,2";
        // A load in progress.
        let (_tx, rx) = std::sync::mpsc::channel();
        app.world_mut().resource_mut::<Pending>().0 = Some(Load {
            done: Mutex::new(rx),
            follow: None,
            place: String::new(),
            progress: Default::default(),
            got: Mutex::default(),
            covered: 0,
        });
        run(&mut app, line);
        app.update();
        assert!(
            said(&app).contains("another ride is being loaded"),
            "{}",
            said(&app)
        );
        app.world_mut().resource_mut::<Pending>().0 = None;
        // In a shared ride the start is a ride alone; the server is not
        // asked, and a world that does not load keeps the shared ride.
        app.world_mut().resource_mut::<Args>().server = Some("127.0.0.1:9".into());
        run(
            &mut app,
            "world.open \"/no/such/world.ocwpkg\" --at 42.5,1.5",
        );
        assert!(
            update_until(&mut app, |w| {
                w.resource::<RideView>()
                    .app_message
                    .as_deref()
                    .is_some_and(|m| {
                        m.starts_with("Could not load the ride: ")
                            && m.ends_with("You are still in the shared ride.")
                    })
            }),
            "{}",
            said(&app)
        );
        assert!(app.world().resource::<Args>().server.is_some());
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// Spec 3.2.1 *Start point on the globe*: keys reach the globe and
    /// back (Tab), the hint says what they do. (Focusing a world's row
    /// flew the globe to it; since 4.7.5 E6 part 2 there are no world
    /// rows.)
    #[test]
    fn change_world_keys_reach_the_globe() {
        use ocw_ui::globe::GlobeView;
        let (mut app, rides) = app("streamed-keys");
        app.insert_resource(ocw_ui::world_list::memory_source(
            "https://files.invalid/worlds/catalogue.json",
            streamed_site_bf(),
            streamed::open_for_tests,
        ));
        run(&mut app, "menu worlds");
        assert!(update_until(&mut app, list_loaded));
        let hint = app
            .world()
            .resource::<ocw_render::menu::MenuView>()
            .hint
            .clone();
        assert!(hint.contains("Tab/Y globe"), "{hint}");
        // Tab: the globe has the keys (the menu does not move).
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Tab);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .release(KeyCode::Tab);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .clear();
        app.update();
        assert!(app.world().resource::<GlobeView>().keys);
        let hint = app
            .world()
            .resource::<ocw_render::menu::MenuView>()
            .hint
            .clone();
        assert!(hint.contains("pick a start"), "{hint}");
        // Back to the list.
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Tab);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .clear();
        app.update();
        assert!(!app.world().resource::<GlobeView>().keys);
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// A menu action (applied in the frame after the console line).
    fn menu(app: &mut App, action: &str) -> String {
        let log = run(app, &format!("menu {action}"));
        app.update();
        log
    }

    /// Whether the menu's page lists a row starting with `prefix`, on
    /// any of its pages (Where to ride's places come first, spec 4.7.5
    /// E6).
    fn listed(w: &World, prefix: &str) -> bool {
        w.resource::<crate::menu::MenuState>()
            .menu
            .all_rows()
            .iter()
            .any(|r| r.label.starts_with(prefix))
    }

    /// Turns the menu's pages (its Next item) until a row starting with
    /// `prefix` shows: its index among the items.
    fn reveal(app: &mut App, prefix: &str) -> usize {
        for _ in 0..10 {
            let items = menu_items(app);
            if let Some(i) = items.iter().position(|i| i.starts_with(prefix)) {
                return i;
            }
            let next = items
                .iter()
                .position(|i| i.starts_with("Next ("))
                .unwrap_or_else(|| panic!("{prefix} not listed: {items:?}"));
            focus_at(app, next);
            menu(app, "select");
        }
        panic!("{prefix} not on the menu's pages")
    }

    /// Moves the menu's focus to item `i`.
    fn focus_at(app: &mut App, i: usize) {
        for _ in 0..30 {
            let f = app
                .world()
                .resource::<crate::menu::MenuState>()
                .menu
                .focus();
            if f == i {
                return;
            }
            menu(app, if f < i { "down" } else { "up" });
        }
        panic!("the focus did not reach item {i}");
    }

    /// The menu's items now.
    fn menu_items(app: &App) -> Vec<String> {
        app.world()
            .resource::<ocw_render::menu::MenuView>()
            .items
            .clone()
    }

    /// Whether the server's list of what is built has come.
    fn list_loaded(w: &World) -> bool {
        matches!(
            w.resource::<ocw_ui::world_list::StreamedWorldsMenu>()
                .0
                .state,
            ocw_client::menu::streamed::ListState::Loaded(_)
        )
    }

    /// One world at the menu layer (spec 4.7.5 E6 part 2, 11.4.3 T4):
    /// opening Where to ride fetches the list of what is built (here from
    /// memory) but lists no world; a featured place names its region as a
    /// hint only, asks "Change the ride?" and, on OK, rides from the road
    /// nearest it (`place.go` → `world.open URL#LAT,LON` →
    /// `ride.switch --world URL#LAT,LON --free-ride`).
    #[test]
    fn where_to_ride_rides_from_a_featured_place_not_a_world() {
        let (mut app, rides) = app("streamed-worlds");
        let blocks = [
            "32N/432/5392/16",
            "32N/448/5392/16",
            "32N/432/5408/16",
            "32N/448/5408/16",
        ];
        let site = Site::earth(&[Region::new("Black Forest", &blocks)]);
        app.insert_resource(ocw_ui::world_list::memory_source(
            CATALOGUE,
            site.files.clone(),
            streamed::open_for_tests,
        ));
        run(&mut app, "menu worlds");
        assert!(update_until(&mut app, list_loaded));
        app.update();
        assert!(!listed(app.world(), "Earth"));
        assert!(!listed(app.world(), "No world"));
        run(&mut app, "menu places-featured");
        app.update();
        let at = reveal(&mut app, "Baden-Baden");
        let items = menu_items(&app);
        assert_eq!(items[at], "Baden-Baden:  Black Forest north");
        focus_at(&mut app, at);
        menu(&mut app, "select");
        assert_eq!(
            app.world().resource::<crate::menu::MenuState>().menu.page(),
            Some(ocw_client::menu::model::Page::ConfirmSwitch)
        );
        let log = menu(&mut app, "select");
        app.update();
        let log = format!(
            "{log}\n{}",
            app.world().resource::<ConsoleState>().log().join("\n")
        );
        assert!(
            log.contains(&format!("opening {}#48.760600,8.239800", site.spec())),
            "{log}"
        );
        let opened = app.world().resource::<streamed::Opened>().0.clone();
        assert_eq!(
            opened,
            [format!(
                "ride.switch --world \"{}#48.760600,8.239800\" --free-ride",
                site.spec()
            )]
        );
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// What an older app left that names a published per-region grid opens
    /// its place on the earth (spec 4.7.5 *The earth is the only published
    /// map*): the kept last ride with its workout, by where it was joined or
    /// the name of its place; a console line; `world.open`. Unknown: said on
    /// the screen, the ride goes on.
    #[test]
    fn what_an_older_app_left_opens_the_earth() {
        use ocw_worldstore::retired::GONE;
        let (mut app, rides) = app("older-app");
        // The local server answers Hello on its own thread. The mock loads
        // below can all finish before its first reply. Start with a rider so
        // that the final check really tests continuity of this ride.
        assert!(update_until(&mut app, |w| client(w).rider_id().is_some()));
        let rider = client(app.world()).rider_id();
        app.insert_resource(ocw_ui::world_list::memory_source(
            CATALOGUE,
            streamed_site_bf(),
            streamed::open,
        ));
        let (tx, loads) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        app.insert_resource(LoaderFor(std::sync::Arc::new(move |args: &Args| {
            let _ = tx
                .lock()
                .unwrap()
                .send((args.world.clone(), args.route.clone()));
            Err("made-up offline".into())
        })));
        let old = "https://files.invalid/worlds/grid/v1/root.json#32N";
        // What the next load opens.
        let next = |app: &mut App| {
            let got = loads.recv_timeout(Duration::from_secs(60)).expect("a load");
            assert!(update_until(app, |w| w.resource::<Loading>().0.is_none()));
            got
        };
        // The earth of the server the app uses.
        let list = streamed::list_url(app.world());
        let earth = |lat: f64, lon: f64| {
            let url = ocw_worldstore::retired::on_the_earth(&list, (lat, lon));
            assert!(url.contains("/worlds/earth/root.json#"), "{url}");
            (Some(url), None)
        };
        let last = |again: &str, place: &str, alone: Option<String>| again::LastRide {
            again: again.into(),
            place: place.into(),
            alone,
            ..default()
        };
        let line = format!("ride.switch --world \"{old}\" --free-ride");
        for (ride, cmd, at) in [
            (last(&line, "Vaduz", None), "ride.again", (47.141, 9.5209)),
            (
                last("room.join forest 48.8 8.3", "The map", Some(line.clone())),
                "ride.again --alone",
                (48.8, 8.3),
            ),
        ] {
            app.world_mut()
                .resource_mut::<again::LastRides>()
                .set_last(ride);
            run(&mut app, cmd);
            assert_eq!(next(&mut app), earth(at.0, at.1), "{cmd}");
        }
        run(&mut app, &format!("{line} --at 48.9,8.4"));
        assert_eq!(next(&mut app), earth(48.9, 8.4));
        run(&mut app, &format!("world.open \"{old}\" --at 48.9,8.4"));
        assert_eq!(next(&mut app), earth(48.9, 8.4));
        // An unknown destination must also leave a Wild ride alone.
        run(&mut app, "rider.wild on");
        assert!(client(app.world()).wild());
        let log = run(&mut app, &line);
        assert!(log.lines().last().unwrap().contains(GONE), "{log}");
        run(&mut app, &format!("world.open \"{old}\" --start 1,2"));
        app.update();
        let said = app.world().resource::<RideView>().app_message.clone();
        assert!(
            said.as_deref().is_some_and(|m| m.contains(GONE)),
            "{said:?}"
        );
        assert!(loads.try_recv().is_err(), "nothing was loaded");
        let current = client(app.world());
        assert_eq!(current.rider_id(), rider, "same rider");
        assert!(current.wild() && current.guidance_suspended());
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// *Ride again* pressed before the world list is there (spec 4.7.5
    /// *The earth is the only published map*): an old route ride waits for
    /// the list instead of being called gone, starts when it comes, and a
    /// server that does not answer is said as that.
    #[test]
    fn an_old_route_ride_waits_for_the_world_list() {
        use ocw_ui::world_list::Inbox;
        let (mut app, rides) = app("older-app-early");
        let asked: std::sync::Arc<Mutex<Option<Inbox>>> = Default::default();
        let inbox = asked.clone();
        let mut source = ocw_ui::world_list::offline_source(CATALOGUE, streamed::open);
        source.fetch =
            std::sync::Arc::new(move |_, i| *inbox.lock().expect("not poisoned") = Some(i));
        app.insert_resource(source);
        let (tx, loads) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        app.insert_resource(LoaderFor(std::sync::Arc::new(move |args: &Args| {
            let _ = tx
                .lock()
                .unwrap()
                .send((args.world.clone(), args.route.clone()));
            Err("made-up offline".into())
        })));
        let last = |app: &mut App, route: &str| {
            let again = format!(
                "ride.switch --world \"https://files.invalid/worlds/grid/v1/root.json#32N\" --route \"{route}\""
            );
            app.world_mut()
                .resource_mut::<again::LastRides>()
                .set_last(again::LastRide {
                    again,
                    place: route.into(),
                    ..default()
                });
        };
        let said = |w: &World, what: &str| {
            let m = w.resource::<RideView>().app_message.clone();
            m.is_some_and(|m| m.contains(what))
        };
        let answer = |a: Result<ocw_worldstore::world_list::WorldList, String>| {
            let i = asked
                .lock()
                .unwrap()
                .take()
                .expect("the list was asked for");
            *i.lock().unwrap() = Some(a);
        };
        last(&mut app, "Listed climb");
        run(&mut app, "ride.again");
        for _ in 0..5 {
            app.update();
        }
        assert_eq!(
            retired::asking(app.world()).as_deref(),
            Some("Listed climb")
        );
        assert!(!said(app.world(), ocw_worldstore::retired::GONE));
        assert!(loads.try_recv().is_err());
        answer(Err("no route to host".into()));
        assert!(update_until(&mut app, |w| said(w, retired::NO_ANSWER)));
        assert_eq!(retired::asking(app.world()), None);
        // Once more: now it answers.
        run(&mut app, "ride.again");
        let site = Site::earth(&[
            Region::new("Made-up Forest", &["32N/448/5408/16"]).with_route(
                "Listed climb",
                (48.8, 8.3),
                (48.9, 8.4),
            ),
        ]);
        answer(Ok(ocw_worldstore::world_list::WorldList {
            worlds: site.listed(),
            ..default()
        }));
        assert!(update_until(&mut app, |w| w
            .resource::<Loading>()
            .0
            .is_some()));
        let (world, route) = loads.recv_timeout(Duration::from_secs(60)).unwrap();
        let world = world.unwrap();
        assert!(world.contains("/worlds/earth/root.json#48.8"), "{world}");
        assert_eq!(route.as_deref(), Some("Listed climb"));
        assert!(update_until(&mut app, |w| w
            .resource::<Loading>()
            .0
            .is_none()));
        // The list is there and has it not.
        last(&mut app, "Nobody's climb");
        let log = run(&mut app, "ride.again");
        assert!(log.contains(ocw_worldstore::retired::GONE), "{log}");
        assert!(loads.try_recv().is_err());
        let _ = std::fs::remove_dir_all(&rides);
    }

    /// Offline (spec 3.2.1): the page says it could not reach the list and
    /// offers a retry; no worlds of this computer and no test routes (one
    /// world, 4.7.5 E6 part 2); the retry fetches again – the server's
    /// worlds are no rows, the retry row goes.
    #[test]
    fn where_to_ride_offline_offers_a_retry_and_lists_no_worlds() {
        let (mut app, rides) = app("streamed-offline");
        app.insert_resource(ocw_ui::world_list::offline_source(
            "https://files.invalid/worlds/catalogue.json",
            streamed::open_for_tests,
        ));
        run(&mut app, "menu worlds");
        assert!(update_until(&mut app, |w| listed(
            w,
            ocw_client::menu::streamed::UNREACHABLE
        )));
        assert!(!listed(app.world(), "Test route: Loop"));
        assert!(!listed(app.world(), "No world"));
        // The retry: the site answers now.
        app.insert_resource(ocw_ui::world_list::memory_source(
            "https://files.invalid/worlds/catalogue.json",
            streamed_site(),
            streamed::open_for_tests,
        ));
        let at = reveal(&mut app, ocw_client::menu::streamed::UNREACHABLE);
        focus_at(&mut app, at);
        menu(&mut app, "select");
        assert!(update_until(&mut app, list_loaded));
        app.update();
        assert!(!listed(app.world(), "Earth"));
        assert!(!listed(
            app.world(),
            ocw_client::menu::streamed::UNREACHABLE
        ));
        let _ = std::fs::remove_dir_all(&rides);
    }
}
