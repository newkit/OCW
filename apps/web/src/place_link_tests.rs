//! Links that name a place of a streamed map (spec 3.2.1 *A place alone
//! is a free ride there*), at the layer the rider meets them: the page's query, parsed as
//! the page does, opens the map lean and starts its ride (spec 11.4.3 T4).
//! The map is a made-up signed earth with a route longer than the road
//! blocks around any place.

use std::path::Path;
use std::sync::Arc;

use bevy::prelude::*;
use ocw_client::menu::places::distance_km;
use ocw_render::RideView;
use ocw_render::console::ConsoleCorePlugin;
use ocw_world::RouteStep;
use ocw_worldstore::stream::made_up::{ROAD_X, earth};
use ocw_worldstore::stream::{MemoryFetch, MemoryStore};

use crate::plugin::{Session, WebSessionPlugin};
use crate::world::{NativeGridDriver, WorldStream};

pub(crate) const ROOT: &str = "https://files.invalid/worlds/earth/root.json";
/// The name of the route the page took (2026-12-28).
const ROUTE: &str = "Vaduz - Malbun";
/// A place 1.4 km along the road, in the block the route starts in.
const NEAR_X: f64 = 1_500.0;

/// The made-up strip `pkg` with route `route` (none: no route) along its
/// whole road.
pub(crate) fn strip(
    mut pkg: ocw_world::WorldPackage,
    route: Option<&str>,
) -> ocw_world::WorldPackage {
    let g = pkg.graph.clone().expect("a graph");
    pkg.routes = Vec::new();
    if let Some(name) = route {
        pkg.routes.push(ocw_world::GraphRoute {
            name: name.into(),
            steps: (g.edges.iter())
                .map(|e| RouteStep::Edge {
                    id: e.id,
                    from_m: 0.0,
                    to_m: e.length_m(),
                })
                .collect(),
            is_loop: false,
            off_road: Default::default(),
        });
    }
    ocw_world::WorldPackage::from_bytes(&pkg.to_bytes()).expect("a package")
}

fn files_below(dir: &Path, url: &str, out: &mut Vec<(String, Vec<u8>)>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        let u = format!("{url}/{}", p.file_name().unwrap().to_str().unwrap());
        if p.is_dir() {
            files_below(&p, &u, out);
        } else {
            out.push((u, std::fs::read(&p).unwrap()));
        }
    }
}

/// The files site with an earth of the strip near Vaduz.
fn site(name: &str, route: bool) -> Vec<(String, Vec<u8>)> {
    let vaduz = strip(earth::vaduz(), route.then_some(ROUTE));
    site_of(name, &[("vaduz", vaduz)])
}

/// The files site with the earth of `regions`.
pub(crate) fn site_of(
    name: &str,
    regions: &[(&str, ocw_world::WorldPackage)],
) -> Vec<(String, Vec<u8>)> {
    let dir = std::env::temp_dir().join(format!("ocw-place-link-{name}-{}", std::process::id()));
    let now = ocw_server::unix_now_ms() / 1000;
    for (i, (region, pkg)) in regions.iter().enumerate() {
        earth::merge(&dir, region, pkg, now - 60 + i as i64);
    }
    let mut files = Vec::new();
    files_below(&dir, ROOT.trim_end_matches("/root.json"), &mut files);
    let _ = std::fs::remove_dir_all(&dir);
    files
}

/// The page at `query` (without `trust-root`), until it rides; else what it
/// says.
pub(crate) fn page(files: &[(String, Vec<u8>)], query: &str) -> Result<App, String> {
    let key = ocw_world::manifest::Hex(earth::root_key().public().public_key.0);
    let (config, warnings) = crate::parse_query(
        &format!("{query}&bots=0&name=Ada%20Rider&tiles=1&keep=2&trust-root={key}"),
        true,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let opts = config.world.clone().expect("a world");
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, ConsoleCorePlugin))
        .insert_resource(Time::<Fixed>::from_hz(f64::from(ocw_core::SIM_TICK_HZ)))
        .insert_resource(RideView::new(ocw_world::Route::test_hills()))
        .add_plugins(WebSessionPlugin { config });
    let shared = app.world().resource::<WorldStream>().shared.clone();
    let fetch = || MemoryFetch::with(files.to_vec());
    let driver = NativeGridDriver::open(
        fetch,
        Arc::new(MemoryStore::default()),
        &opts,
        false,
        &shared,
    )?;
    app.insert_resource(driver);
    let start = std::time::Instant::now();
    while !(app.world().contains_resource::<Session>()
        && ocw_ui::places::here(app.world()).is_some())
    {
        if let Some(e) = shared.lock().unwrap().progress.error.clone() {
            return Err(e);
        }
        assert!(start.elapsed().as_secs() < 30, "{query}: no ride, no word");
        app.update();
    }
    Ok(app)
}

fn on_road(x: f64) -> (f64, f64) {
    earth::on_road(&earth::vaduz(), x)
}

fn route_of(app: &App) -> Option<String> {
    let c = &app.world().resource::<Session>().0.client;
    c.route_plan().map(|p| p.name.clone())
}

/// Blocks held and blocks of the zone.
fn blocks(app: &App) -> (usize, usize) {
    let s = app.world().resource::<WorldStream>();
    s.lean_blocks().expect("a lean ride")
}

/// WebKit, 2026-12-28: `world=<earth root.json>#LAT,LON` without `route=`
/// and `free=1` did not start ("route "Vaduz - Malbun" does not fit the
/// road graph: … edge … is not in the road graph"): the roads around the
/// place were read, the first route listed on them was ridden – and a route
/// is listed in the block it starts in, whole or not. So it failed near the
/// start of a route, as at Vaduz, and went well elsewhere. A link that names
/// only a place is a free ride there.
#[test]
fn a_link_with_only_a_place_is_a_free_ride_there() {
    let files = site("place", true);
    // In the block the route starts in, and far from it.
    let (near, far) = (on_road(NEAR_X), on_road(30_000.0));
    let said = |at: (f64, f64)| format!("{:.6}%2C{:.6}", at.0, at.1);
    let (n, f) = (said(near), said(far));
    let mut wrong = Vec::new();
    for (q, at) in [
        (format!("?world={ROOT}%23{n}"), near),
        (format!("?world={ROOT}%23{n}&free=1"), near),
        (format!("?world={ROOT}%23{f}"), far),
        // The place in an option of its own wins over the address's.
        (format!("?world={ROOT}%23{f}&at={n}"), near),
        (format!("?world={ROOT}%23{n}&at={f}"), far),
        (format!("?world={ROOT}%23{n}&at={f}&free=1"), far),
    ] {
        match page(&files, &q) {
            Err(e) => wrong.push(format!("{q}: {e}")),
            Ok(app) => {
                let km = distance_km(ocw_ui::places::here(app.world()).unwrap(), at);
                let (held, all) = blocks(&app);
                if km > 0.3 || route_of(&app).is_some() || held >= all {
                    let r = route_of(&app);
                    wrong.push(format!("{q}: {km:.1} km off, {r:?}, {held}/{all} blocks"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A place in another region than the one the address opens by itself
/// (none named: the earth's first region; or another place in it): the
/// place in the option is the start, so its land is read. It said "No road
/// within 3 km of the start point" on the earth of 2026-12-28 (Andorra
/// opened, `at=` in Vaduz).
#[test]
fn a_place_in_another_region_is_ridden_there() {
    let files = site_of(
        "regions",
        &[
            ("andorra", strip(earth::andorra(), Some("Ada's Andorra"))),
            ("vaduz", strip(earth::vaduz(), Some(ROUTE))),
        ],
    );
    let (vaduz, andorra) = (on_road(NEAR_X), earth::on_road(&earth::andorra(), NEAR_X));
    let said = |at: (f64, f64)| format!("{:.6}%2C{:.6}", at.0, at.1);
    let (v, a) = (said(vaduz), said(andorra));
    // The map alone opens in Andorra.
    let app = page(&files, &format!("?world={ROOT}")).unwrap();
    assert_eq!(route_of(&app).as_deref(), Some("Ada's Andorra"));
    let mut wrong = Vec::new();
    for (q, at) in [
        (format!("?world={ROOT}&at={v}"), vaduz),
        (format!("?world={ROOT}&at={v}&free=1"), vaduz),
        (format!("?world={ROOT}&at={a}"), andorra),
        (format!("?world={ROOT}%23{a}&at={v}"), vaduz),
        (format!("?world={ROOT}%23{v}&at={a}"), andorra),
        // A place picked, riding alone: before every other place, as the
        // ride's start takes it.
        (format!("?world={ROOT}&pick={v}"), vaduz),
        (format!("?world={ROOT}%23{a}&at={a}&pick={v}"), vaduz),
    ] {
        match page(&files, &q) {
            Err(e) => wrong.push(format!("{q}: {e}")),
            Ok(app) => {
                let km = distance_km(ocw_ui::places::here(app.world()).unwrap(), at);
                let (held, all) = blocks(&app);
                if km > 0.3 || route_of(&app).is_some() || held >= all {
                    let r = route_of(&app);
                    wrong.push(format!("{q}: {km:.1} km off, {r:?}, {held}/{all} blocks"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // A named route's address stays, and so does a server's: its ride
    // starts where the server says.
    let spec = |q: &str| crate::parse_query(q, true).0.world.unwrap().spec;
    let here = format!("{ROOT}#{:.6},{:.6}", andorra.0, andorra.1);
    let q = format!("?world={ROOT}%23{a}&at={v}&route=somewhere");
    assert_eq!(spec(&q), here);
    let q = format!("?world={ROOT}%23{a}&pick={v}&server=https%3A%2F%2F203.0.113.7%3A47801");
    assert_eq!(spec(&q), here);
}

/// The page's own link of this kind: *Leave* in an earth room whose ride
/// has no route (index.html put the room's `world=…#LAT,LON` in the
/// address, and nothing else of the ride).
#[test]
fn leaving_a_room_on_the_earth_rides_on_alone() {
    let files = site("leave", true);
    let at = on_road(NEAR_X);
    let room = format!(
        "?together=1&room=friends&server=https%3A%2F%2F203.0.113.7%3A47801&cert-hash={}&world={ROOT}%23{:.6}%2C{:.6}",
        "ab".repeat(32),
        at.0,
        at.1
    );
    let left = crate::leave_query(&room);
    assert_eq!(left, format!("?world={ROOT}%23{:.6}%2C{:.6}", at.0, at.1));
    let app = page(&files, &left).unwrap();
    assert!(distance_km(ocw_ui::places::here(app.world()).unwrap(), at) < 0.3);
    assert_eq!(route_of(&app), None);
}

/// A named route is still ridden, also from an address with a place; and a
/// link that names the map alone rides its first route (spec 3.2.1 M3, as
/// `--world` alone), with the route's roads read – else a free ride.
#[test]
fn a_named_route_and_a_map_alone_ride_the_route() {
    let files = site("route", true);
    let at = on_road(30_000.0);
    for q in [
        format!(
            "?world={ROOT}%23{:.6}%2C{:.6}&route=vaduz-malbun",
            at.0, at.1
        ),
        format!("?world={ROOT}"),
    ] {
        let app = page(&files, &q).unwrap_or_else(|e| panic!("{q}: {e}"));
        assert_eq!(route_of(&app).as_deref(), Some(ROUTE), "{q}");
        let here = ocw_ui::places::here(app.world()).unwrap();
        assert!(distance_km(here, on_road(ROAD_X.0)) < 0.3, "{q}");
    }
    let app = page(&site("no-route", false), &format!("?world={ROOT}")).unwrap();
    assert_eq!(route_of(&app), None);
    let (held, all) = blocks(&app);
    assert!(held < all, "{held} of {all} blocks");
}
