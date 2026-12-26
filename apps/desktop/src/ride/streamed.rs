//! World → Change world's streamed worlds on the desktop (spec 3.2.1
//! *World menu*): the server's world list (`ocw_ui::world_list`) fetched
//! on a thread over the pinned hosts, and `world.open SPEC` as the ride
//! switch: a ride alone there, also from a shared ride, which the rider
//! leaves for it (as in the browser). The list's URL follows the server the app uses
//! (`net.public_server` / `net.server`; `$OCW_WORLD_CATALOGUE` for a test
//! site); a world installed here is ridden from its installed copy.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use ocw_client::menu::streamed::StreamedWorlds;
use ocw_client::public;
use ocw_ui::world_list::{KeptList, StreamedWorldsMenu, WorldListPlugin, WorldListSource};
use ocw_world::manifest::UnsignedPolicy;
use ocw_worldstore::world_list::{ListCache, ListTrust, ListedKind, StartAt, list_url_for};

use super::RideCatalog;
use super::choice::{RideChoice, WorldMode};
use super::pages::Catalog;

pub fn build(app: &mut App) {
    if !app.is_plugin_added::<WorldListPlugin>() {
        app.add_plugins(WorldListPlugin);
    }
    app.add_systems(Startup, insert_source);
}

/// The list's URL for the server the app uses.
pub fn list_url(world: &World) -> String {
    if let Ok(u) = std::env::var("OCW_WORLD_CATALOGUE")
        && !u.trim().is_empty()
    {
        return u;
    }
    let join = super::public::url(world);
    list_url_for(
        join.as_deref(),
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
fn switch_choice(world: &World, spec: &str, start: Option<StartAt>) -> Result<RideChoice, String> {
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
    let at = match start {
        Some(StartAt::LatLon(lat, lon)) => Some((*lat, *lon)),
        Some(StartAt::Local(_)) => None,
        None => ocw_worldstore::stream::grid::split_suffix(spec).2,
    };
    let Some(at) = at else {
        return Some(match start {
            Some(_) => "the picked start".into(),
            None => "the streamed world".into(),
        });
    };
    // The place itself (the start is at its coordinates), not one near by.
    let place = ocw_ui::places::recent(world)
        .into_iter()
        .chain(places::featured())
        .find(|p| !p.name.is_empty() && places::distance_km(at, (p.lat, p.lon)) < 0.05);
    Some(place.map_or_else(
        || ocw_client::menu::streamed::lat_lon_label(at.0, at.1),
        |p| p.name,
    ))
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

/// The ride switches `world.open` asked for (tests).
/// The public server's rooms for Where to ride (spec 3.2.1 *Riding with
/// others at a place*).
fn rooms_source() -> ocw_ui::rooms::RoomsSource {
    ocw_ui::rooms::RoomsSource {
        url: Arc::new(super::public::url),
        fetch: Arc::new(|url, inbox| {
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
        }),
        join: |world, j| {
            super::public::start_room(
                world,
                super::public::Pick {
                    room: j.room.clone(),
                    lat: j.lat,
                    lon: j.lon,
                },
            )
        },
        joined: super::public::joined,
        riding: |world, _| {
            let link = crate::reconnect::link(world)?;
            let info = world
                .get_resource::<ocw_ui::world_list::StreamedWorldsMenu>()?
                .0
                .rooms
                .info
                .as_ref()?;
            let server = ocw_protocol::join::JoinLink::parse(&info.link).ok()?;
            (server.server_spec() == link.server_spec()).then(|| {
                link.room
                    .clone()
                    .unwrap_or_else(|| public::MAIN_ROOM.to_owned())
            })
        },
        // A shared ride on the desktop has its zone's whole graph.
        roads_ready: |_, _, _| true,
    }
}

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
