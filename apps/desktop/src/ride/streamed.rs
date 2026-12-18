//! World → Change world's streamed worlds on the desktop (spec 3.2.1
//! *World menu*): the server's world list (`ocw_ui::world_list`) fetched
//! on a thread over the pinned hosts, and `world.open SPEC` as the ride
//! switch (in a shared session the host's `WorldRequest`, as every
//! switch). The list's URL follows the server the app uses
//! (`net.public_server` / `net.server`; `$OCW_WORLD_CATALOGUE` for a test
//! site); a world installed here is ridden from its installed copy.

use std::sync::Arc;

use bevy::prelude::*;
use ocw_client::menu::streamed::StreamedWorlds;
use ocw_client::public;
use ocw_render::console::ConsoleState;
use ocw_ui::world_list::{StreamedWorldsMenu, WorldListPlugin, WorldListSource};
use ocw_worldstore::world_list::{ListedKind, list_url_for};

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

/// The desktop's source (a test app's own, inserted before, is kept;
/// unit tests never touch the network: their default site does not
/// answer).
fn insert_source(world: &mut World) {
    if world.contains_resource::<WorldListSource>() {
        return;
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
    world.insert_resource(WorldListSource {
        url,
        fetch: Arc::new(move |url, inbox| {
            let hosts = hosts.clone();
            let spawned = std::thread::Builder::new()
                .name("ocw-world-list".into())
                .spawn({
                    let inbox = inbox.clone();
                    move || {
                        let got = ocw_worldstore::world_list::fetch_blocking(&url, hosts);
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

/// `world.open SPEC [--start X,Z]`: a free ride in the streamed world
/// (its installed copy when this computer has the same package version),
/// from the road nearest X,Z when given (a start point picked on the
/// globe, spec 3.2.1 *Start point on the globe*).
fn open(world: &mut World, spec: &str, start: Option<[f64; 2]>) -> Result<String, String> {
    let line = switch_line(world, spec, start)?;
    world.resource_mut::<ConsoleState>().queue(line);
    Ok(format!("opening {spec}"))
}

/// The ride switch `world.open SPEC [--start X,Z]` runs.
fn switch_line(world: &World, spec: &str, start: Option<[f64; 2]>) -> Result<String, String> {
    if spec.is_empty() {
        return Err("world.open needs a world URL".into());
    }
    let local = world.get_resource::<StreamedWorldsMenu>().and_then(|m| {
        let listed = m.0.worlds().iter().find(|w| w.spec == spec)?;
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
        mode: WorldMode::FreeRide {
            start: start.map(|[x, z]| (x, z)),
        },
    }
    .to_line())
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

/// Whether a world of this computer's list is one the server lists (it
/// is shown once, as the server's).
pub fn listed_by_server(s: &StreamedWorlds, e: &ocw_worldstore::discover::WorldEntry) -> bool {
    s.lists(&e.spec)
        || s.worlds().iter().any(|w| match &w.kind {
            ListedKind::Package { id, version } => {
                e.source != ocw_worldstore::discover::Source::Streamed
                    && &e.id == id
                    && e.version == *version
            }
            ListedKind::Grid { version, zone } => c_grid_key(e) == format!("grid/{version}#{zone}"),
        })
}

/// A listed grid's key from its spec (`…/grid/VERSION/root.json#ZONE`).
fn c_grid_key(e: &ocw_worldstore::discover::WorldEntry) -> String {
    let Some((path, zone)) = e.spec.rsplit_once('#') else {
        return String::new();
    };
    let Some(dir) = path.strip_suffix("/root.json") else {
        return String::new();
    };
    let version = dir.rsplit('/').next().unwrap_or_default();
    format!("grid/{version}#{zone}")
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
    start: Option<[f64; 2]>,
) -> Result<String, String> {
    let line = switch_line(world, spec, start)?;
    world
        .get_resource_or_insert_with(Opened::default)
        .0
        .push(line);
    Ok(format!("opening {spec}"))
}
