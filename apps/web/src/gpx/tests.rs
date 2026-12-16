//! The browser's GPX import (spec 2.7 stage 3) on the made-up
//! Liechtenstein strip (`ocw_worldstore::stream::made_up`, an unsigned
//! grid served from memory): a chosen file is imported in the page's
//! background job with the preview's progress, report and map; renamed,
//! kept and ridden (the page starts again on `?route=gpx:KEY`); "after a
//! reload" the kept route is listed and rides on the world's roads; on a
//! new version of the world it is matched again from its kept GPX (G6);
//! a GPX outside every known world gets the clear refusal. Made-up
//! tracks and names only.

use super::*;
use bevy::input::keyboard::KeyboardInput;
use ocw_client::menu::gpx_preview::GpxPhase;
use ocw_render::console::ConsoleCorePlugin;
use ocw_world::grid::files::{GridIndex, INDEX_FILE, INDEX_FORMAT, grid_files};
use ocw_worldstore::stream::made_up;

const V1: &str = "2026.12.15";
const V2: &str = "2026.12.20";

fn spec(version: &str) -> String {
    format!("https://grid.invalid/strip/{version}/{INDEX_FILE}#32N")
}

/// Version `version` of the strip (edges of `edge_m` from id `first_id`)
/// as a site in memory.
fn site(version: &str, edge_m: f64, first_id: u64) -> NativeGpxSite {
    let pkg = made_up::package(edge_m, first_id);
    let (zone, files) = grid_files(&pkg).unwrap();
    let base = format!("https://grid.invalid/strip/{version}/");
    let mut all: Vec<(String, Vec<u8>)> = files
        .iter()
        .map(|(p, b)| (format!("{base}{p}"), b.clone()))
        .collect();
    let index = GridIndex {
        format: INDEX_FORMAT,
        version: version.into(),
        source: pkg.name.clone(),
        zones: vec![zone],
    };
    all.push((format!("{base}{INDEX_FILE}"), index.to_json().into_bytes()));
    NativeGpxSite {
        fetch: ocw_worldstore::stream::MemoryFetch::with(all),
        store: Arc::default(),
    }
}

/// A made-up GPX along the strip's road from `a_km` to `b_km`, a point
/// every 20 m, with times as a watch writes them.
fn gpx_along(a_km: f64, b_km: f64) -> String {
    let frame = made_up::frame();
    let n = ((b_km - a_km).abs() * 50.0).ceil() as usize;
    let mut s = String::from(
        "<?xml version=\"1.0\"?>\n<gpx version=\"1.1\" creator=\"Made-up watch\"><trk><name>Ada's strip ride</name><trkseg>\n",
    );
    for i in 0..=n {
        let x = (a_km + (b_km - a_km) * i as f64 / n as f64) * 1000.0;
        let (lat, lon) = frame.unproject([x, made_up::ROAD_Z + 4.0]);
        s.push_str(&format!(
            "<trkpt lat=\"{lat:.7}\" lon=\"{lon:.7}\"><ele>420</ele><time>2026-12-15T08:{:02}:{:02}Z</time></trkpt>\n",
            (i / 60) % 60,
            i % 60
        ));
    }
    s.push_str("</trkseg></trk></gpx>\n");
    s
}

fn options(version: &str, route: Option<&str>) -> crate::world::WorldOptions {
    crate::world::WorldOptions {
        allow_unsigned: true,
        free_ride: route.is_none(),
        route: route.map(str::to_owned),
        ..crate::world::WorldOptions::new(&spec(version))
    }
}

/// A page: the import's plugin on `opts`, the routes in `storage`, the
/// grid `site`.
fn page(opts: crate::world::WorldOptions, storage: &PageStorage, site: NativeGpxSite) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
        .add_message::<KeyboardInput>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<crate::routes::OpenedRoute>()
        .init_resource::<NativePicked>()
        .insert_resource(GpxStorage(storage.clone()))
        .insert_resource(site)
        .add_plugins(WebGpxPlugin { options: opts });
    app
}

fn run(app: &mut App, line: &str) {
    app.world_mut()
        .resource_mut::<ConsoleState>()
        .queue(line.to_string());
    app.update();
}

fn phase(app: &App) -> GpxPhase {
    app.world().resource::<GpxPreviewMenu>().state.phase.clone()
}

#[test]
fn a_gpx_is_imported_previewed_kept_and_ridden_again_after_a_reload() {
    let storage = PageStorage::memory();
    let mut app = page(options(V1, None), &storage, site(V1, 4000.0, 100));
    app.update();
    // The file the chooser read (`window.ocw.importGpx` does the same).
    app.world_mut()
        .resource_mut::<NativePicked>()
        .0
        .push(("ada-strip.gpx".into(), Ok(gpx_along(4.0, 40.0))));
    app.update();
    assert!(
        matches!(phase(&app), GpxPhase::Reading { .. }),
        "{:?}",
        phase(&app)
    );
    // The background job: only the blocks along the track, then the
    // preview.
    for _ in 0..3 {
        app.update();
    }
    let GpxPhase::Ready(p) = phase(&app) else {
        panic!("{:?}", phase(&app));
    };
    assert_eq!(p.name, "Ada's strip ride");
    assert_eq!(p.blocks, (3, 4), "the western block is never fetched");
    assert!((p.length_m - 36_000.0).abs() < 600.0, "{}", p.length_m);
    assert!(p.trim_near_home);
    assert_eq!(p.track.len(), p.off_road.len());
    assert!(p.track.len() > 100);
    let text = ocw_client::menu::gpx_preview::text(&app.world().resource::<GpxPreviewMenu>().state);
    assert!(
        text.iter().any(|l| l.contains("3 of 4 map blocks fetched")),
        "{text:?}"
    );
    // The progress went through "fetching N of M map blocks" (the page's
    // fetches counted).
    let site_fetch = &app.world().resource::<NativeGpxSite>().fetch;
    let blocks: std::collections::BTreeSet<String> = site_fetch
        .requests()
        .into_iter()
        .map(|(u, _)| u)
        .filter(|u| u.ends_with(".ocwblock"))
        .collect();
    assert_eq!(blocks.len(), 3, "{blocks:?}");
    // Trim off: imported again (the blocks now from the page's store).
    run(&mut app, "gpx.trim off");
    for _ in 0..3 {
        app.update();
    }
    let GpxPhase::Ready(p) = phase(&app) else {
        panic!("{:?}", phase(&app));
    };
    assert!(!p.trim_near_home);
    // Renamed, kept and ridden: the page starts again on it.
    run(&mut app, "gpx.name Bea's strip ride");
    run(&mut app, "gpx.ride");
    app.update();
    let opened = app
        .world()
        .resource::<crate::routes::OpenedRoute>()
        .0
        .clone();
    assert_eq!(opened.as_deref(), Some("gpx:bea-s-strip-ride"));
    let store = GpxRouteStore(storage.clone());
    let kept = store.list();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name, "Bea's strip ride");
    assert_eq!(kept[0].version, V1);
    assert!(kept[0].world.starts_with("grid/32n/"), "{}", kept[0].world);
    let text = store.route_text("bea-s-strip-ride").unwrap();
    assert!(text.contains("\nname Bea's strip ride\n"), "{text}");
    assert!(
        text.contains("# gpx-source bea-s-strip-ride.source.gpx"),
        "{text}"
    );
    assert!(text.contains("# gpx-trim no"), "{text}");
    let gpx = store.kept_gpx("bea-s-strip-ride").unwrap();
    assert!(!gpx.contains("<time>"), "stripped (G3)");

    // "After a reload": the page on `?route=gpx:KEY` with the same
    // storage – listed, and ridden on the world's roads.
    let mut again = page(
        options(V1, Some("gpx:bea-s-strip-ride")),
        &storage,
        site(V1, 4000.0, 100),
    );
    again.update();
    let gpx = again.world().resource::<WebGpx>().clone();
    let StartImported::Ready(ride) = gpx.start() else {
        panic!("{:?}", gpx.start());
    };
    assert_eq!(gpx.entries(&kept[0].world)[0].name, "Bea's strip ride");
    let pkg = made_up::package(4000.0, 100);
    let net = ocw_world::RoadNetwork::new(pkg.graph.clone().unwrap());
    let plan = crate::world::imported_plan(&net, &ride).unwrap();
    assert!((plan.length_m() - 36_000.0).abs() < 600.0);
    // The page's ride starts on it.
    let w = crate::world::world_ride_on(
        &pkg,
        None,
        &options(V1, Some("gpx:bea-s-strip-ride")),
        "Ada Rider",
        crate::world::RideStart::Imported(&ride),
        None,
    )
    .unwrap();
    assert!(
        w.description
            .starts_with("imported route Bea's strip ride of "),
        "{}",
        w.description
    );
}

#[test]
fn a_kept_route_is_matched_again_on_a_new_version_of_the_world() {
    let storage = PageStorage::memory();
    let mut app = page(options(V1, None), &storage, site(V1, 4000.0, 100));
    app.update();
    start_import(app.world_mut(), "ada-strip.gpx", gpx_along(4.0, 40.0)).unwrap();
    for _ in 0..4 {
        app.update();
    }
    assert!(
        matches!(phase(&app), GpxPhase::Ready(_)),
        "{:?}",
        phase(&app)
    );
    run(&mut app, "gpx.ride");
    app.update();
    let store = GpxRouteStore(storage.clone());
    let old = store.route_text("ada-s-strip-ride").unwrap();
    // The world's new version: the road rebuilt with other edges.
    let mut again = page(
        options(V2, Some("gpx:ada-s-strip-ride")),
        &storage,
        site(V2, 2500.0, 700),
    );
    again.update();
    let gpx = again.world().resource::<WebGpx>().clone();
    let StartImported::Ready(ride) = gpx.start() else {
        panic!("{:?}", gpx.start());
    };
    assert_ne!(ride.route_text, old, "matched again");
    assert_eq!(store.get("ada-s-strip-ride").unwrap().version, V2);
    assert!(ride.route_text.contains("\nname Ada's strip ride\n"));
    let pkg = made_up::package(2500.0, 700);
    let net = ocw_world::RoadNetwork::new(pkg.graph.clone().unwrap());
    assert!(crate::world::imported_plan(&net, &ride).is_ok());
    // The old text does not fit the new roads (why it was matched again).
    let stale = ImportedRide {
        route_text: old,
        ..ride
    };
    let e = crate::world::imported_plan(&net, &stale).unwrap_err();
    assert!(e.contains("another version"), "{e}");
}

#[test]
fn a_gpx_outside_every_known_world_is_refused_clearly() {
    let storage = PageStorage::memory();
    let mut app = page(options(V1, None), &storage, site(V1, 4000.0, 100));
    app.update();
    // Far north of the strip (made up).
    let far = gpx_along(4.0, 10.0).replace("lat=\"47.", "lat=\"52.");
    start_import(app.world_mut(), "far-away.gpx", far).unwrap();
    for _ in 0..3 {
        app.update();
    }
    let GpxPhase::Failed { file, error } = phase(&app) else {
        panic!("{:?}", phase(&app));
    };
    assert_eq!(file, "far-away.gpx");
    assert!(
        error.contains("outside every known world: the nearest is"),
        "{error}"
    );
    // Cancel drops it; nothing is kept.
    run(&mut app, "gpx.cancel");
    app.update();
    assert_eq!(phase(&app), GpxPhase::Idle);
    assert!(GpxRouteStore(storage).list().is_empty());
}

#[test]
fn a_page_without_a_grid_world_says_so() {
    let storage = PageStorage::memory();
    let opts = crate::world::WorldOptions::new("europe/liechtenstein");
    let mut app = page(opts, &storage, NativeGpxSite::default());
    app.update();
    let e = start_import(app.world_mut(), "x.gpx", String::new()).unwrap_err();
    assert!(e.contains("not a streamed grid world"), "{e}");
}
