//! The route library in the desktop's route list (spec 2.7 *The route
//! library*, 4.7.1 *Routes*): Navi → Routes lists the files site's routes
//! of the loaded world (`routes.json`) beside the package's own routes
//! (section `ROUT`) and the user's route files.
//!
//! - **Cached and offline-safe:** the list is read from the last verified
//!   `routes.json` in the world cache (`<world cache>/routes/`); when the
//!   menu opens, a fresh copy is fetched in the background (at most every
//!   [`REFRESH_EVERY`]), verified against the trusted roots and kept only
//!   if it is not older. No network: the cached list stays.
//! - **Downloaded on choice:** a library route is fetched when it is
//!   chosen (`ride.library-route ID`), checked by its SHA-256, kept in the
//!   cache and ridden as a GPX route matched onto the package's roads
//!   (`ride.switch --world W --route-gpx FILE`); a route already kept
//!   rides at once, also offline.
//! - **Shown once:** a library route with the name of a package route is
//!   not listed (`ocw_worldstore::route_library::for_world`).
//!
//! The library's URL: `OCW_ROUTE_LIBRARY` (empty or `off`: none), else
//! the files site's; tests set [`RouteLibrarySite`] (no test touches the
//! network).

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use bevy::prelude::*;
use clap::{Arg, ArgAction, Command};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_worldstore::route_library::{LibraryCache, LibraryRoute, RouteIndex};

use super::choice::{RideChoice, WorldMode};
use super::{CurrentRide, Loading};
use crate::Args;

/// How often the menu fetches `routes.json` again.
pub const REFRESH_EVERY: Duration = Duration::from_secs(30 * 60);

/// A library route as the route list shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryEntry {
    pub id: String,
    pub name: String,
    pub length_m: f64,
    pub climb_m: f64,
    /// The kept GPX file (rides without the network); `None`: downloaded
    /// when chosen.
    pub cached: Option<PathBuf>,
}

/// The route library's URL for tests and app runs (instead of
/// `OCW_ROUTE_LIBRARY` / the files site's).
#[derive(Resource, Clone)]
pub struct RouteLibrarySite {
    pub url: String,
}

/// The library's `routes.json` URL, `None` when there is none.
pub fn library_url(world: &World) -> Option<String> {
    if let Some(s) = world.get_resource::<RouteLibrarySite>() {
        return Some(s.url.clone()).filter(|u| !u.is_empty());
    }
    if cfg!(test) {
        return None;
    }
    match std::env::var("OCW_ROUTE_LIBRARY") {
        Ok(u) if u.trim().is_empty() || u.trim() == "off" => None,
        Ok(u) => Some(u.trim().to_string()),
        Err(_) => Some(ocw_worldstore::route_library::DEFAULT_ROUTES_URL.into()),
    }
}

/// The library's cache: `<world cache>/routes/`.
pub fn cache(args: &Args) -> LibraryCache {
    LibraryCache::new(crate::worlds::cache(args).root().join("routes"))
}

/// The cached index, verified with this run's trust (`None`: none yet or
/// it does not verify).
fn cached_index(args: &Args) -> Option<RouteIndex> {
    let opts = crate::worlds::load_options(args).ok()?;
    cache(args).index(&opts.trust, opts.now_unix_s)
}

/// The library routes the list shows for the world `world_id` beside the
/// package routes `package_names` (see the module docs).
pub fn entries(args: &Args, world_id: &str, package_names: &[&str]) -> Vec<LibraryEntry> {
    let Some(index) = cached_index(args) else {
        return Vec::new();
    };
    let c = cache(args);
    ocw_worldstore::route_library::for_world(&index, world_id, package_names)
        .into_iter()
        .map(|r| LibraryEntry {
            id: r.id.clone(),
            name: r.name.clone(),
            length_m: r.length_m,
            climb_m: r.climb_m,
            cached: c.cached(r),
        })
        .collect()
}

/// The background fetch of `routes.json` and the last one's time.
#[derive(Resource, Default)]
pub struct LibraryRefresh {
    last: Option<Instant>,
    rx: Option<Mutex<Receiver<Result<(), String>>>>,
}

/// A finished download: the kept file or why not.
type Fetched = Result<PathBuf, String>;

/// A library route being downloaded (its id and the result), and the last
/// download's error (a note in the route list).
#[derive(Resource, Default)]
pub struct LibraryDownload {
    pending: Option<(String, Mutex<Receiver<Fetched>>)>,
    pub error: Option<String>,
}

fn http_config(args: &Args) -> ocw_worldstore::http::HttpConfig {
    ocw_worldstore::http::HttpConfig {
        hosts: ocw_client::public::world_hosts(&args.world_extra_hosts),
        ..Default::default()
    }
}

/// Fetches `routes.json` in the background if the last fetch is older than
/// [`REFRESH_EVERY`] (called when the menu opens).
pub fn refresh_index(world: &mut World) {
    let Some(url) = library_url(world) else {
        return;
    };
    world.init_resource::<LibraryRefresh>();
    let r = world.resource::<LibraryRefresh>();
    if r.rx.is_some() || r.last.is_some_and(|t| t.elapsed() < REFRESH_EVERY) {
        return;
    }
    let args = world.resource::<Args>().clone();
    let Ok(opts) = crate::worlds::load_options(&args) else {
        return;
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let config = http_config(&args);
    let c = cache(&args);
    std::thread::spawn(move || {
        let r = ocw_worldstore::route_library::fetch_index(
            &config,
            &url,
            &c,
            &opts.trust,
            opts.now_unix_s,
        )
        .map(|_| ());
        let _ = tx.send(r);
    });
    let mut r = world.resource_mut::<LibraryRefresh>();
    r.last = Some(Instant::now());
    r.rx = Some(Mutex::new(rx));
}

/// A fetched index lists its routes at once; a failed fetch keeps the
/// cached list (offline).
fn finish_refresh(world: &mut World) {
    let Some(mut r) = world.get_resource_mut::<LibraryRefresh>() else {
        return;
    };
    let Some(rx) = r.rx.as_ref() else {
        return;
    };
    let got = match rx.lock().expect("not poisoned").try_recv() {
        Ok(got) => got,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => Err("the fetch ended".into()),
    };
    r.rx = None;
    match got {
        Ok(()) => super::refresh_catalog(world),
        Err(e) => warn!("route library: {e} (the cached list stays)"),
    }
}

/// The loaded world's id and its package's route names.
fn loaded_world(world: &World) -> Result<(String, String), String> {
    let cur = world.resource::<CurrentRide>();
    let w = cur
        .world
        .as_ref()
        .ok_or("no world package loaded: library routes are ridden on its roads")?;
    if w.net.is_none() {
        return Err("this world package has no road graph (format OCWPKG02 needed)".into());
    }
    Ok((w.details.id.clone(), w.spec.clone()))
}

/// The ride of a kept library route: its GPX matched onto the package.
fn ride_file(world: &mut World, spec: String, file: PathBuf) -> Result<String, String> {
    super::begin_switch(
        world,
        RideChoice::World {
            world: spec,
            mode: WorldMode::Gpx(file),
        },
    )
}

/// `ride.library-route ID [--download-only]`: rides the library route ID
/// (downloading and checking it first when it is not kept yet).
pub fn choose(world: &mut World, id: &str, ride: bool) -> Result<String, String> {
    let (world_id, spec) = loaded_world(world)?;
    let args = world.resource::<Args>().clone();
    let index =
        cached_index(&args).ok_or("no route library here yet (open the menu online once)")?;
    let route: LibraryRoute = index
        .route(id)
        .cloned()
        .ok_or_else(|| format!("no library route {id:?}"))?;
    if route.world != world_id {
        return Err(format!(
            "{} is a route of {}, not of the loaded world ({world_id})",
            route.name, route.world
        ));
    }
    let c = cache(&args);
    if let Some(file) = c.cached(&route) {
        return if ride {
            ride_file(world, spec, file)
        } else {
            Ok(format!("{} is kept: {}", route.name, file.display()))
        };
    }
    let url = library_url(world).ok_or("no route library configured (OCW_ROUTE_LIBRARY)")?;
    world.init_resource::<LibraryDownload>();
    if world.resource::<LibraryDownload>().pending.is_some() {
        return Err("a library route is being downloaded; try again when it is done".into());
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let config = http_config(&args);
    let r = route.clone();
    std::thread::spawn(move || {
        let _ = tx.send(ocw_worldstore::route_library::fetch_route(
            &config, &url, &r, &c,
        ));
    });
    let mut d = world.resource_mut::<LibraryDownload>();
    d.pending = Some((if ride { spec } else { String::new() }, Mutex::new(rx)));
    d.error = None;
    if world.resource::<Loading>().0.is_none() {
        world.resource_mut::<Loading>().0 = Some(format!("Downloading route {} ...", route.name));
    }
    Ok(format!("downloading {} ({})", route.name, route.id))
}

/// A finished download: kept and checked → ridden (if asked); failed →
/// a note in the route list.
fn finish_download(world: &mut World) {
    let (spec, got) = {
        let Some(mut d) = world.get_resource_mut::<LibraryDownload>() else {
            return;
        };
        let Some((_, rx)) = d.pending.as_ref() else {
            return;
        };
        let got = match rx.lock().expect("not poisoned").try_recv() {
            Ok(got) => got,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("the download ended".into()),
        };
        let (spec, _) = d.pending.take().expect("pending");
        if let Err(e) = &got {
            d.error = Some(e.clone());
        }
        (spec, got)
    };
    if world
        .resource::<Loading>()
        .0
        .as_deref()
        .is_some_and(|l| l.starts_with("Downloading route"))
    {
        world.resource_mut::<Loading>().0 = None;
    }
    match got {
        Ok(file) if !spec.is_empty() => {
            if let Err(e) = ride_file(world, spec, file) {
                warn!("library route: {e}");
                world.resource_mut::<LibraryDownload>().error = Some(e);
            }
        }
        Ok(_) => super::refresh_catalog(world),
        Err(e) => {
            warn!("library route: {e}");
            super::refresh_catalog(world);
        }
    }
}

pub fn build(app: &mut App) {
    app.init_resource::<LibraryRefresh>()
        .init_resource::<LibraryDownload>()
        .add_systems(Update, (finish_refresh, finish_download));
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.library-route")
            .about("Ride a route of the route library (Navi -> Routes): downloaded and checked first if it is not kept yet")
            .arg(Arg::new("id").required(true))
            .arg(
                Arg::new("download-only")
                    .long("download-only")
                    .action(ArgAction::SetTrue)
                    .help("Only download and keep it"),
            ),
        |world, m| {
            let id = m.get_one::<String>("id").expect("required").clone();
            choose(world, &id, !m.get_flag("download-only"))
        },
    ))
    .console_values("ride.library-route", "id", |world, _| {
        super::refresh_catalog(world);
        world
            .resource::<super::RideCatalog>()
            .0
            .library_routes
            .iter()
            .map(|r| r.id.clone())
            .collect()
    });
}
