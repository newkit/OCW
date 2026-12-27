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

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use bevy::prelude::*;
use clap::{Arg, ArgAction, Command};
use ocw_protocol::v1;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_worldstore::route_library::{LibraryCache, LibraryRoute, RouteIndex};

use super::choice::{RideChoice, WorldMode};
use super::{CurrentRide, Loading};
use crate::Args;

/// How often the menu fetches `routes.json` again.
pub const REFRESH_EVERY: Duration = Duration::from_secs(30 * 60);

pub use ocw_client::menu::routes::LibraryEntry;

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
            kept: c.cached(r).is_some(),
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
    let w = world
        .get_resource::<CurrentRide>()
        .and_then(|c| c.world.as_ref())
        .ok_or("no world package loaded: library routes are ridden on its roads")?;
    if w.net.is_none() {
        return Err("this world package has no road graph (format OCWPKG02 needed)".into());
    }
    Ok((w.details.id.clone(), w.spec.clone()))
}

/// The library route a kept file is (`<cache>/<id>/<version>/route.gpx`):
/// its id and version; `None` for any other file.
pub fn library_of(args: &Args, file: &Path) -> Option<(String, u32)> {
    let rel = file.strip_prefix(cache(args).dir()).ok()?;
    let parts: Vec<String> = rel
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let (last, rest) = parts.split_last()?;
    if last != ocw_worldstore::route_library::ROUTE_FILE {
        return None;
    }
    let (version, id) = rest.split_last()?;
    if id.is_empty() {
        return None;
    }
    Some((id.join("/"), version.parse().ok()?))
}

/// The edge list of a hosted ride on a library route (spec 2.7 Q2 (a),
/// *Host a ride* while riding one): the route as the host's app matched it,
/// named in every Welcome of the hosted server, so the riders who join ride
/// the same edges. `None` for any other ride.
pub fn hosted_route(args: &Args, course: &ocw_server::Course) -> Option<v1::RouteEdges> {
    let file = args.route_gpx.as_ref()?;
    let (id, version) = library_of(args, file)?;
    let ocw_server::Course::RouteRide { net, plan } = course else {
        return None;
    };
    Some(ocw_protocol::route_edges_to_wire(
        &ocw_world::GraphRoute::from_plan(plan, net),
        Some((&id, version)),
    ))
}

/// Keeps a route the server sent as an edge list (spec 2.7 Q2 (a)) as a
/// graph-route file, `<world cache>/routes/shared/<name>.route`, which the
/// ride loads like a route file (`package`: the server's road graph name
/// and fingerprint).
pub fn keep_sent_route(
    args: &Args,
    edges: &v1::RouteEdges,
    package: Option<(&str, u64)>,
) -> Result<PathBuf, String> {
    let route = ocw_protocol::route_edges_from_wire(edges)?;
    let dir = cache(args).dir().join("shared");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut stem = ocw_worldstore::route_library::name_key(&route.name);
    if stem.is_empty() {
        stem = "route".into();
    }
    let file = dir.join(format!("{stem}.route"));
    std::fs::write(&file, route.to_text(package))
        .map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(file)
}

/// A shared ride (spec 2.7 Q2 (a)): the host's app matches the kept GPX
/// file onto the loaded package and sends the server the edge list.
fn share_file(world: &mut World, spec: String, file: PathBuf) -> Result<String, String> {
    let args = world.resource::<Args>().clone();
    let (net, projection) = {
        let w = world
            .get_resource::<CurrentRide>()
            .and_then(|c| c.world.as_ref())
            .ok_or("no world package loaded")?;
        (
            w.net
                .clone()
                .ok_or("this world package has no road graph")?,
            w.projection,
        )
    };
    // Library routes lie on the roads (spec 2.7 *Routes come from GPX
    // files*); an edge list carries road steps only.
    let report = super::setup::match_gpx_file(
        &file,
        &net,
        projection,
        &ocw_world::matching::MatchParams::default(),
    )?;
    let route = ocw_world::GraphRoute::from_plan(&report.plan, &net);
    let lib = library_of(&args, &file);
    let edges =
        ocw_protocol::route_edges_to_wire(&route, lib.as_ref().map(|(i, v)| (i.as_str(), *v)));
    super::ask_server_edges(world, &spec, edges)
}

/// The ride of a kept library route: its GPX matched onto the package
/// (alone), or sent to the server as an edge list (a shared ride).
fn ride_file(world: &mut World, spec: String, file: PathBuf) -> Result<String, String> {
    if world.resource::<Args>().server.is_some()
        && !world.contains_resource::<super::host::Hosting>()
    {
        return share_file(world, spec, file);
    }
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
    if !ocw_world::grid::same_world(&route.world, &world_id) {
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
