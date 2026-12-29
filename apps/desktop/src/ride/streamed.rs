//! World → Change world's streamed worlds on the desktop (spec 3.2.1
//! *World menu*): the server's world list (`ocw_ui::world_list`) fetched
//! on a thread over the pinned hosts, and `world.open SPEC` as the ride
//! switch: a ride alone there, also from a shared ride, which the rider
//! leaves for it (as in the browser). The list's URL follows the server the app uses
//! (`net.public_server` / `net.server`; `$OCW_WORLD_CATALOGUE` for a test
//! site); a world installed here is ridden from its installed copy.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use bevy::prelude::*;
use ocw_client::menu::streamed::StreamedWorlds;
use ocw_client::menu::where_to_ride::{HereAsk, OwnRoute};
use ocw_client::public;
use ocw_ui::world_list::{KeptList, StreamedWorldsMenu, WorldListPlugin, WorldListSource};
use ocw_world::manifest::UnsignedPolicy;
use ocw_worldstore::world_list::{
    ListCache, ListTrust, ListedArea, ListedKind, ListedWorld, StartAt, list_url_for,
};

use ocw_ui::planned::PlannedSource;

use super::RideCatalog;
use super::choice::{RideChoice, WorldMode};
use super::pages::Catalog;

pub fn build(app: &mut App) {
    if !app.is_plugin_added::<WorldListPlugin>() {
        app.add_plugins(WorldListPlugin);
    }
    app.init_resource::<OwnRead>()
        .add_systems(Startup, insert_source)
        .insert_resource(ocw_ui::where_to_ride::WhereSource {
            own: read_own_routes,
            here: look_here,
            can_host: true,
        });
}

/// The list's URL for the server the app uses.
pub fn list_url(world: &World) -> String {
    if let Ok(u) = std::env::var("OCW_WORLD_CATALOGUE")
        && !u.trim().is_empty()
    {
        return u;
    }
    list_url_of(super::public::url(world).as_deref())
}

/// [`list_url`] before there is an app: the public server's.
pub(super) fn default_list_url() -> String {
    match std::env::var("OCW_WORLD_CATALOGUE") {
        Ok(u) if !u.trim().is_empty() => u,
        _ => list_url_of(Some(public::selected().join_info())),
    }
}

fn list_url_of(join: Option<&str>) -> String {
    list_url_for(
        join,
        public::PUBLIC_JOIN_INFO,
        ocw_worldstore::http::DEFAULT_CATALOGUE_URL,
    )
}

/// The last list, kept beside the worlds (shown until the server
/// answers, and offline).
const KEPT_FILE: &str = "world-list.json";

fn read_kept(path: &std::path::Path) -> ListCache {
    std::fs::read_to_string(path)
        .ok()
        .map(|t| ListCache::from_json(&t))
        .unwrap_or_default()
}

/// The desktop's source (a test app's own, inserted before, is kept;
/// unit tests never touch the network: their default site does not
/// answer).
fn insert_source(world: &mut World) {
    if world.contains_resource::<WorldListSource>() {
        return;
    }
    world.insert_resource(rooms_source());
    if !world.contains_resource::<PlannedSource>() {
        world.insert_resource(planned_source());
    }
    let url = list_url(world);
    if cfg!(test) {
        world.insert_resource(ocw_ui::world_list::offline_source(&url, open));
        return;
    }
    let extra = world
        .get_resource::<ocw_ui::settings::UserSettings>()
        .map_or_else(String::new, |s| s.value("worlds.extra_hosts").to_string())
        .replace("none", "");
    let hosts = public::world_hosts(&extra);
    // The globe's place and road names (spec 4.7.5 E4): the files the
    // root lists, each checked by its SHA-256.
    world.insert_resource(ocw_ui::globe_names::NameFetch(Box::new(
        ocw_ui::far_view::NativeFetch::default(),
    )));
    // The roads of the graph blocks under the globe's view close in
    // (spec 3.2.1), through the stream cache.
    if let Some(args) = world.get_resource::<crate::Args>() {
        match crate::world_stream::GlobeBlocksNative::new(args) {
            Ok(f) => world.insert_resource(ocw_ui::globe_roads::GlobeBlockFetch(Box::new(f))),
            Err(e) => warn!("the globe fetches no graph blocks: {e}"),
        }
    }
    // The trusted keys as for any world, and the list kept from the last
    // run.
    let opts = world
        .get_resource::<crate::Args>()
        .and_then(|a| crate::worlds::load_options(a).ok());
    let trust = opts
        .as_ref()
        .map_or_else(ListTrust::default, |o| ListTrust {
            trust: o.trust.clone(),
            now_unix_s: o.now_unix_s,
            // As the ride would take them: an unsigned grid is no world here.
            policy: if o.allow_unsigned {
                UnsignedPolicy::Warn
            } else {
                UnsignedPolicy::Refuse
            },
        });
    let file: Option<PathBuf> = opts.as_ref().map(|o| o.cache.root().join(KEPT_FILE));
    let cache = file.as_deref().map(read_kept).unwrap_or_default();
    let kept = cache.list(&url, &trust).map(|l| KeptList {
        worlds: l.worlds,
        fetched_unix_s: cache.fetched_unix_s,
    });
    let cache = Arc::new(Mutex::new(cache));
    world.insert_resource(WorldListSource {
        url,
        kept,
        fetch: Arc::new(move |url, inbox| {
            let hosts = hosts.clone();
            let (cache, file) = (cache.clone(), file.clone());
            let trust = ListTrust {
                now_unix_s: ocw_worldstore::now_unix_s(),
                ..trust.clone()
            };
            let spawned = std::thread::Builder::new()
                .name("ocw-world-list".into())
                .spawn({
                    let inbox = inbox.clone();
                    move || {
                        let old = cache.lock().map(|c| c.clone()).unwrap_or_default();
                        let got = ocw_worldstore::world_list::fetch_blocking(
                            &url,
                            hosts,
                            trust,
                            old.clone(),
                        )
                        .map(|(list, new)| {
                            if let Some(f) = file.as_deref()
                                && let Err(e) = keep(f, &old, &new)
                            {
                                warn!("{}: {e}", f.display());
                            }
                            if let Ok(mut c) = cache.lock() {
                                *c = new;
                            }
                            list
                        });
                        if let Ok(mut g) = inbox.lock() {
                            *g = Some(got);
                        }
                    }
                });
            if let Err(e) = spawned
                && let Ok(mut g) = inbox.lock()
            {
                *g = Some(Err(format!("cannot start: {e}")));
            }
        }),
        open,
    });
}

/// Writes the list's cache when it changed.
fn keep(path: &std::path::Path, old: &ListCache, new: &ListCache) -> Result<(), String> {
    if old == new && path.is_file() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    ocw_worldstore::stream::disk::write_atomic(path, new.to_json().as_bytes())
}

/// `world.open SPEC [--start X,Z | --at LAT,LON]`: a free ride in the
/// streamed world (its installed copy when this computer has the same
/// package version), from the road nearest the start when given (a start
/// point picked on the globe, spec 3.2.1 *Start point on the globe*). Why
/// it does not start is the answer (`ocw_ui::world_list` says it on the
/// screen). In a shared ride - as its host too - the server is not asked:
/// the rider leaves it once the world has loaded
/// ([`super::begin_alone`]).
pub(super) fn open(
    world: &mut World,
    spec: &str,
    start: Option<StartAt>,
) -> Result<String, String> {
    let choice = switch_choice(world, spec, start)?;
    // The line that opens it again once its key is trusted: this one, not
    // the switch the server would be asked for.
    let again = ocw_client::menu::streamed::open_line_at(spec, start);
    super::begin_alone(world, choice, again)
}

/// The ride switch of `world.open`.
pub(super) fn switch_choice(
    world: &World,
    spec: &str,
    start: Option<StartAt>,
) -> Result<RideChoice, String> {
    if spec.is_empty() {
        return Err("world.open needs a world URL".into());
    }
    let local = world.get_resource::<StreamedWorldsMenu>().and_then(|m| {
        let listed = m.0.globe_worlds().iter().find(|w| w.spec == spec)?;
        let ListedKind::Package { id, version } = &listed.kind else {
            return None;
        };
        world
            .get_resource::<RideCatalog>()?
            .0
            .worlds
            .iter()
            .find(|e| {
                e.source != ocw_worldstore::discover::Source::Streamed
                    && &e.id == id
                    && e.version == *version
                    && e.is_rideable()
            })
            .map(|e| e.spec.clone())
    });
    let target = local.unwrap_or_else(|| spec.to_owned());
    Ok(RideChoice::World {
        world: target,
        mode: WorldMode::FreeRide { start },
    })
}

/// Where a streamed world's ride starts, for the loading line (its spec is
/// a URL): the featured or recent place there, else the coordinates.
/// `None`: not a streamed world (its own name says it).
pub(super) fn place_label(world: &World, choice: &RideChoice) -> Option<String> {
    use ocw_client::menu::places;
    let RideChoice::World {
        world: spec,
        mode: WorldMode::FreeRide { start },
    } = choice
    else {
        return None;
    };
    if !super::is_streamed_spec(spec) {
        return None;
    }
    let listed = listed_world(world, spec);
    let at = match start {
        Some(StartAt::LatLon(lat, lon)) => Some((*lat, *lon)),
        Some(StartAt::Local(p)) => listed.as_ref().and_then(|w| match w.area.as_ref()? {
            ListedArea::Blocks { frame, .. } => Some(frame.unproject(*p)),
            ListedArea::Bounds(_) => None,
        }),
        None => ocw_worldstore::stream::grid::split_suffix(spec).2,
    };
    let Some(at) = at else {
        return Some(listed.map_or_else(
            || "The map".into(),
            |w| ocw_render::font::readable(&w.title),
        ));
    };
    // The place itself (the start is at its coordinates), not one near by.
    let place = ocw_ui::places::recent(world)
        .into_iter()
        .chain(places::featured())
        .find(|p| !p.name.is_empty() && places::distance_km(at, (p.lat, p.lon)) < 0.05);
    if let Some(p) = place {
        return Some(p.name);
    }
    let names = world.get_resource::<ocw_ui::globe_names::GlobeNames>();
    let worlds = world.get_resource::<StreamedWorldsMenu>();
    let files = names
        .zip(worlds)
        .map(|(n, w)| n.store.place_files(w.0.globe_worlds()))
        .unwrap_or_default();
    Some(match places::place_at(&files, at.0, at.1) {
        Some((p, _)) => format!("Near {}", p.name),
        None => ocw_client::menu::streamed::lat_lon_label(at.0, at.1),
    })
}

/// The listed world a ride's spec opens: also when it was given by the
/// earth's newest (`…/earth/root.json`) or with a place of its own.
fn listed_world(world: &World, spec: &str) -> Option<ListedWorld> {
    let all = world.get_resource::<StreamedWorldsMenu>()?.0.globe_worlds();
    let found = all.iter().find(|w| w.spec == spec);
    // The site's only map.
    let site = |s: &str| s.split_once("/earth/").map(|p| p.0.to_owned());
    let only = || {
        let w = all.first().filter(|_| all.len() == 1)?;
        (site(spec).is_some() && site(spec) == site(&w.spec)).then_some(w)
    };
    found.or_else(only).cloned()
}

/// What a ride's load is called on the strip while it loads (spec 3.2.8
/// *Loading*): a room by its name, a route by its name, else the place.
pub(crate) fn strip_label(world: &World, choice: &RideChoice, joins: bool) -> Option<String> {
    let room = || {
        let p = world.get_resource::<super::again::JoinedPublic>()?;
        let id = p.0.as_ref().map_or("", |p| p.room.as_str());
        Some(super::again::room_name(world, id))
    };
    joins
        .then(room)
        .flatten()
        .or_else(|| route_label(choice))
        .or_else(|| place_label(world, choice))
}

/// Looks on a thread which of `asks` ride from this device alone.
fn look_here(world: &World, asks: Vec<HereAsk>, to: ocw_ui::where_to_ride::HereInbox) {
    let keys: Vec<String> = asks.iter().map(|a| a.key.clone()).collect();
    let put = |to: &ocw_ui::where_to_ride::HereInbox, key: String, here: bool| {
        if let Ok(mut g) = to.lock() {
            g.push((key, here));
        }
    };
    let files = world
        .get_resource::<crate::Args>()
        .ok_or_else(|| "no settings".to_owned())
        .and_then(crate::world_stream::on_device);
    let inbox = to.clone();
    let spawned = files.and_then(|files| {
        std::thread::Builder::new()
            .name("ocw-on-device".into())
            .spawn(move || {
                for a in asks {
                    let (lat, lon) = a.at;
                    let got = if a.route {
                        files.route(&a.spec, lat, lon)
                    } else {
                        files.free_ride(&a.spec, lat, lon)
                    };
                    if let Err(e) = &got {
                        debug!("offline, {lat:.4} {lon:.4}: {e}");
                    }
                    put(&inbox, a.key, got.is_ok());
                }
            })
            .map_err(|e| e.to_string())
    });
    if let Err(e) = spawned {
        warn!("this device's maps are not looked at: {e}");
        for k in keys {
            put(&to, k, false);
        }
    }
}

/// The rider's GPX files as read, by path: read again only when changed.
#[derive(Resource, Clone, Default)]
struct OwnRead(Arc<Mutex<HashMap<PathBuf, ReadFile>>>);

/// A file's time and size, and what is in it.
type ReadFile = ((Option<SystemTime>, u64), Option<OwnRoute>);

/// The rider's GPX files for *Where to ride*, read on a thread: those of the
/// routes folder and Downloads, and the ones kept beside imported routes.
fn read_own_routes(world: &World, to: ocw_ui::where_to_ride::OwnInbox) {
    let mut dirs = match super::user_routes_dir(world) {
        Some(d) => vec![d],
        None => Vec::new(),
    };
    // (A test's own folder is all there is.)
    if !world.contains_resource::<super::RoutesDirFor>() {
        dirs.extend(dirs::download_dir());
    }
    let read = world.resource::<OwnRead>().clone();
    let put = to.clone();
    let spawned = std::thread::Builder::new()
        .name("ocw-own-routes".into())
        .spawn(move || {
            let got = match read.0.lock() {
                Ok(mut read) => own_routes(&dirs, OWN_BYTES, &mut read),
                Err(_) => Vec::new(),
            };
            if let Ok(mut g) = to.lock() {
                *g = Some(got);
            }
        });
    if let Err(e) = spawned {
        warn!("the GPX files are not read: {e}");
        if let Ok(mut g) = put.lock() {
            *g = Some(Vec::new());
        }
    }
}

/// At most so many files, the newest; none bigger than this (bytes), and not
/// more than that of all of them.
const OWN_FILES: usize = 200;
const OWN_FILE_BYTES: u64 = 20_000_000;
const OWN_BYTES: u64 = 200_000_000;
/// The points kept of each, for its line on the globe.
const OWN_POINTS: usize = 2000;

fn own_routes(
    dirs: &[PathBuf],
    all_bytes: u64,
    read: &mut HashMap<PathBuf, ReadFile>,
) -> Vec<OwnRoute> {
    let mut files: Vec<(PathBuf, (Option<SystemTime>, u64))> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("gpx"))
                // A console line cannot name it.
                && !p.to_string_lossy().contains('"')
        })
        .filter_map(|p| {
            let m = p.metadata().ok()?;
            let of = (m.modified().ok(), m.len());
            (m.len() <= OWN_FILE_BYTES).then_some((p, of))
        })
        .collect();
    files.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.cmp(&b.0)));
    files.dedup();
    files.truncate(OWN_FILES);
    let mut sum = 0;
    files.retain(|(_, (_, len))| {
        sum += len;
        sum <= all_bytes
    });
    read.retain(|p, _| files.iter().any(|f| f.0 == *p));
    let mut out = Vec::new();
    for (p, of) in files {
        if read.get(&p).is_none_or(|r| r.0 != of) {
            let got = own_route(&p);
            read.insert(p.clone(), (of, got));
        }
        out.extend(read[&p].1.clone());
    }
    out
}

fn own_route(path: &std::path::Path) -> Option<OwnRoute> {
    let text = std::fs::read_to_string(path).ok()?;
    let gpx = ocw_world::gpx::Gpx::parse(&text).ok()?;
    if gpx.points.len() < 2 {
        return None;
    }
    let stem = path.file_stem()?.to_string_lossy();
    let name = gpx
        .name
        .as_deref()
        .map(ocw_render::font::readable)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| ocw_render::font::readable(stem.trim_end_matches(".source")));
    let ele: Vec<f64> = gpx.points.iter().filter_map(|p| p.ele).collect();
    let last = gpx.points.len() - 1;
    let step = gpx.points.len().div_ceil(OWN_POINTS);
    Some(OwnRoute {
        name,
        path: path.display().to_string(),
        km: gpx.length_m() / 1000.0,
        climb_m: (ele.len() == gpx.points.len()).then(|| climb_m(&ele)),
        points: Arc::new(
            gpx.points
                .iter()
                .enumerate()
                .filter(|(i, _)| i % step == 0 || *i == last)
                .map(|(_, p)| [p.lat, p.lon, p.ele.unwrap_or(f64::NAN)])
                .collect(),
        ),
    })
}

/// The climb of measured heights: rises under 5 m are the sensor's.
fn climb_m(ele: &[f64]) -> f64 {
    let (mut low, mut sum) = (ele[0], 0.0);
    for &h in ele {
        if h > low + 5.0 {
            sum += h - low;
            low = h;
        } else if h < low {
            low = h;
        }
    }
    sum
}

/// The route ridden on a streamed world, for the start room's strip (spec
/// 3.2.8: "Vaduz - Malbun: loading …"; the world's spec is a URL). `None`:
/// no streamed world, or no named route.
pub(super) fn route_label(choice: &RideChoice) -> Option<String> {
    let RideChoice::World { world, mode } = choice else {
        return None;
    };
    let stem = |f: &std::path::Path| f.file_stem().map(|s| s.to_string_lossy().into_owned());
    match mode {
        _ if !super::is_streamed_spec(world) => None,
        WorldMode::Route(r) => Some(r.clone()),
        WorldMode::Gpx(f) | WorldMode::RouteFile(f) => stem(f),
        _ => None,
    }
}

/// The rows' state with what this computer has: the worlds cached or
/// installed here and the world ridden now.
pub fn shown(world: &World, c: &Catalog) -> StreamedWorlds {
    let mut s = world
        .get_resource::<StreamedWorldsMenu>()
        .map(|m| m.0.clone())
        .unwrap_or_default();
    s.cached = cached_keys(c);
    s.riding = c.world.as_ref().map(|w| w.spec.clone());
    s
}

/// The keys of the worlds this computer has: installed packages
/// (`id@version`), the grids rides opened (`grid/VERSION#ZONE` and their
/// specs).
pub fn cached_keys(c: &Catalog) -> Vec<String> {
    let mut out: Vec<String> = c
        .worlds
        .iter()
        .flat_map(|w| w.members())
        .filter(|e| e.source != ocw_worldstore::discover::Source::Streamed)
        .map(|e| format!("{}@{}", e.id, e.version))
        .collect();
    for g in &c.grids {
        out.push(g.spec.clone());
        if let (Some(v), Some(z)) = (&g.version, &g.zone) {
            out.push(format!("grid/{v}#{z}"));
        }
    }
    out
}

/// Asks a server on a thread of its own (tests: none answers).
fn fetch_text(url: String, inbox: ocw_ui::rooms::TextInbox) {
    let to = inbox.clone();
    let spawned = std::thread::Builder::new()
        .name("ocw-rooms".into())
        .spawn(move || {
            let got = if cfg!(test) {
                Err(format!("{url}: connection refused"))
            } else {
                super::public::fetch_status(&url)
            };
            if let Ok(mut g) = to.lock() {
                *g = Some(got);
            }
        });
    if let Err(e) = spawned
        && let Ok(mut g) = inbox.lock()
    {
        *g = Some(Err(format!("cannot start: {e}")));
    }
}

/// The last list of planned rides, beside the list of worlds.
const PLANNED_FILE: &str = "planned-rides.json";

fn planned_file(world: &World) -> Option<PathBuf> {
    let args = world.get_resource::<crate::Args>()?;
    let opts = crate::worlds::load_options(args).ok()?;
    Some(opts.cache.root().join(PLANNED_FILE))
}

/// The public server's planned rides (spec 3.2.8 stage 7).
fn planned_source() -> PlannedSource {
    PlannedSource {
        fetch: Arc::new(fetch_text),
        save: Some(save_calendar),
        kept: |world| std::fs::read_to_string(planned_file(world)?).ok(),
        keep: |world, text| {
            let Some(p) = planned_file(world) else { return };
            // (A small file, on a thread: a network home may be slow.)
            let _ = std::thread::Builder::new()
                .name("ocw-planned".into())
                .spawn(move || {
                    let dir = p.parent().map_or(Ok(()), std::fs::create_dir_all);
                    let went = dir.map_err(|e| e.to_string()).and_then(|()| {
                        ocw_worldstore::stream::disk::write_atomic(&p, text.as_bytes())
                    });
                    if let Err(e) = went {
                        warn!("{}: {e}", p.display());
                    }
                });
        },
        subscribed: Some(ocw_ui::planned::SubscribedStore {
            load: |world| std::fs::read_to_string(subscribed_file(world)?).ok(),
            save: save_subscribed,
        }),
        now: None,
        zone: None,
    }
}

/// The rides subscribed to on this computer, beside the last list.
const SUBSCRIBED_FILE: &str = "subscribed-rides.json";

fn subscribed_file(world: &World) -> Option<PathBuf> {
    Some(planned_file(world)?.with_file_name(SUBSCRIBED_FILE))
}

/// On a thread like the list; of two in a row the later one stays (of the
/// same file: the tests' apps run side by side, each with its own).
fn save_subscribed(world: &World, text: String) {
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    static WRITTEN: Mutex<BTreeMap<PathBuf, u64>> = Mutex::new(BTreeMap::new());
    let Some(p) = subscribed_file(world) else {
        return;
    };
    let mine = NEXT.fetch_add(1, Ordering::SeqCst);
    let write = move || {
        let mut written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
        if written.get(&p).is_some_and(|last| *last > mine) {
            return;
        }
        written.insert(p.clone(), mine);
        let dir = p.parent().map_or(Ok(()), std::fs::create_dir_all);
        let went = dir
            .map_err(|e| e.to_string())
            .and_then(|()| ocw_worldstore::stream::disk::write_atomic(&p, text.as_bytes()));
        if let Err(e) = went {
            warn!("{}: {e}", p.display());
        }
    };
    let _ = std::thread::Builder::new()
        .name("ocw-subscribed".into())
        .spawn(write);
}

/// A planned ride's calendar file into the OCW folder's `Calendar`; the same
/// ride has the same file.
fn save_calendar(world: &mut World, name: &str, text: &str) -> Result<String, String> {
    let home = world
        .get_resource::<crate::home::Home>()
        .ok_or("this computer has no home folder")?;
    let dir = home.dirs.calendar();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(name);
    ocw_worldstore::stream::disk::write_atomic(&path, text.as_bytes())?;
    Ok(home.shown(&path))
}

/// The public server's rooms for Where to ride (spec 3.2.1 *Riding with
/// others at a place*).
fn rooms_source() -> ocw_ui::rooms::RoomsSource {
    ocw_ui::rooms::RoomsSource {
        url: Arc::new(super::public::url),
        fetch: Arc::new(fetch_text),
        join: |world, j| {
            super::public::start_room(
                world,
                super::public::Pick {
                    room: j.room.clone(),
                    at: j.at,
                },
            )
        },
        joined: super::public::joined,
        riding: |world, url| {
            let link = crate::reconnect::link(world)?;
            let info = world
                .get_resource::<ocw_ui::world_list::StreamedWorldsMenu>()?
                .0
                .rooms
                .info
                .as_ref();
            on_server(link, info.map(|i| i.link.as_str()), url).then(|| {
                link.room
                    .clone()
                    .unwrap_or_else(|| public::MAIN_ROOM.to_owned())
            })
        },
        // A shared ride on the desktop has its zone's whole graph.
        roads_ready: |_, _, _| true,
    }
}

/// Whether `link` leads to the public server: by the join link it gave, or,
/// before the list of rooms was asked for (a ride from a join link), by the
/// host its join info is at.
fn on_server(link: &ocw_protocol::join::JoinLink, given: Option<&str>, url: &str) -> bool {
    match given {
        Some(l) => ocw_protocol::join::JoinLink::parse(l)
            .is_ok_and(|s| s.server_spec() == link.server_spec()),
        None => public::host_of(url)
            .trim_matches(['[', ']'])
            .eq_ignore_ascii_case(&link.host),
    }
}

/// The ride switches `world.open` asked for (tests).
#[cfg(test)]
#[derive(Resource, Default)]
pub struct Opened(pub Vec<String>);

/// `world.open` for tests: records the switch line instead of loading.
#[cfg(test)]
pub fn open_for_tests(
    world: &mut World,
    spec: &str,
    start: Option<StartAt>,
) -> Result<String, String> {
    let line = switch_choice(world, spec, start)?.to_line();
    world
        .get_resource_or_insert_with(Opened::default)
        .0
        .push(line);
    Ok(format!("opening {spec}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ride from a join link: the app knows that it is the public server's
    /// before it has asked for the open rooms.
    #[test]
    fn a_ride_from_a_link_is_on_the_public_server() {
        let link = |s: &str| ocw_protocol::join::JoinLink::parse(s).expect("a link");
        let l = link("ocw://rooms.invalid:47800?room=ride-7");
        let url = "https://rooms.invalid/join.json";
        assert!(on_server(&l, None, url));
        assert!(!on_server(&l, None, "https://other.invalid/join.json"));
        assert!(on_server(&l, Some("ocw://rooms.invalid:47800"), url));
        assert!(!on_server(&l, Some("ocw://rooms.invalid:47801"), url));
    }

    fn gpx(points: usize) -> String {
        let pts: String = (0..points)
            .map(|i| {
                let lat = 47.0 + i as f64 * 1e-4;
                format!("<trkpt lat=\"{lat:.5}\" lon=\"9.5\"><ele>400</ele></trkpt>")
            })
            .collect();
        format!(
            "<gpx version=\"1.1\" creator=\"Made-up watch\"><trk><trkseg>{pts}</trkseg></trk></gpx>"
        )
    }

    /// A folder of long recordings: each is read once until it changes, its
    /// line is thinned but whole, and together they have a limit, the newest
    /// first.
    #[test]
    fn own_files_are_read_once_thinned_and_limited() {
        let dir = std::env::temp_dir().join(format!("ocw-own-gpx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let at = |s| std::time::UNIX_EPOCH + std::time::Duration::from_secs(s);
        let put = |name: &str, points: usize, s: u64| {
            let p = dir.join(name);
            std::fs::write(&p, gpx(points)).unwrap();
            let f = std::fs::File::options().write(true).open(&p).unwrap();
            f.set_modified(at(s)).unwrap();
            p
        };
        let long = put("long.gpx", 50_001, 1_000);
        put("new.gpx", 50, 2_000);
        let dirs = [dir.clone()];
        let mut read = HashMap::new();
        let got = own_routes(&dirs, OWN_BYTES, &mut read);
        assert_eq!(got.len(), 2);
        assert_eq!(
            (got[0].name.as_str(), got[1].name.as_str()),
            ("new", "long")
        );
        let p = &got[1].points;
        assert!(p.len() <= OWN_POINTS + 1, "{}", p.len());
        assert_eq!((p[0][0], p[p.len() - 1][0]), (47.0, 52.0));
        assert!((got[1].km - 556.0).abs() < 2.0, "{}", got[1].km);
        // Again: the same points, not read ones.
        let again = own_routes(&dirs, OWN_BYTES, &mut read);
        assert!(Arc::ptr_eq(&again[1].points, p));
        let small = std::fs::metadata(&long).unwrap().len();
        assert_eq!(own_routes(&dirs, small, &mut read).len(), 1);
        assert_eq!(read.len(), 1, "forgotten with it");
        put("new.gpx", 80, 3_000);
        let changed = own_routes(&dirs, OWN_BYTES, &mut read);
        assert_eq!(changed[0].points.len(), 80);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
