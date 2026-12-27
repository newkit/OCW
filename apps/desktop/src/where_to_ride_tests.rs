//! The start room's *Where to ride* (spec 3.2.8 stage 6) as the rider meets
//! it: the globe on the wall, a place's card, a free ride and a route from
//! it, a point of the globe, the rider's own GPX file, a room, offline, and
//! what the loading strip says. Headless, with the desktop's plugins and a
//! made-up signed earth on this computer.

use bevy::prelude::*;
use ocw_client::globe::geo::distance_km;
use ocw_client::menu::model::{Action, Page};
use ocw_client::menu::pages::Page as Sub;
use ocw_client::menu::where_to_ride::With;
use ocw_render::menu::{MenuPointer, MenuPointerEvent, MenuView};
use ocw_ui::globe::{GlobeMarks, GlobeView};
use ocw_ui::menu::MenuState;
use ocw_ui::menu_walk::{Driver, Via};
use ocw_ui::where_to_ride::WhereState;
use ocw_ui::world_list::StreamedWorldsMenu;
use ocw_worldstore::serve::RangeServer;
use ocw_worldstore::stream::made_up::{self, earth};
use ocw_worldstore::world_list::StartAt;

use crate::Args;
use crate::ride::choice::{RideChoice, WorldMode};
use crate::ride::tests::list_of;
use crate::ride::{Pending, RoutesDirFor};
use crate::room_list_tests::{frames, page, riding, to_the_list, until, view};
use crate::room_tests::{no_ride, run};
use crate::walk_tests::{app_with, temp};

const ROUTE: &str = "Strip climb";

/// The strip near Vaduz with one route, 6.5 km from its west end on.
fn strip() -> ocw_world::package::WorldPackage {
    use ocw_world::graph_route::{GraphRoute, RouteStep};
    let mut pkg = earth::vaduz();
    let steps = pkg
        .graph
        .as_ref()
        .expect("a graph")
        .edges
        .iter()
        .take(13)
        .map(|e| RouteStep::Edge {
            id: e.id,
            from_m: 0.0,
            to_m: e.length_m(),
        })
        .collect();
    pkg.routes = vec![GraphRoute {
        name: ROUTE.into(),
        steps,
        is_loop: false,
        off_road: Default::default(),
    }];
    ocw_world::package::WorldPackage::from_bytes(&pkg.to_bytes()).expect("a package")
}

/// The app at the list of its room, with the made-up earth as its map
/// server and an empty routes folder.
fn room(name: &str) -> (App, RangeServer, std::path::PathBuf) {
    let dir = temp(name);
    let files = dir.join("site");
    earth::merge(
        &files.join("worlds/earth"),
        "vaduz",
        &strip(),
        ocw_worldstore::now_unix_s() - 60,
    );
    let key = dir.join("earth-root.pub.json");
    std::fs::write(&key, earth::root_key().public().to_json()).unwrap();
    let site = RangeServer::dir(&files, "127.0.0.1:0").unwrap();
    let mut app = app_with(&dir, &["--start-room"]);
    app.world_mut().resource_mut::<Args>().trust_root.push(key);
    let routes = dir.join("routes");
    std::fs::create_dir_all(&routes).unwrap();
    app.insert_resource(RoutesDirFor(routes));
    let list = list_of(&app, &site.url());
    app.insert_resource(list);
    // (The app's own was made before the key was trusted.)
    let args = app.world().resource::<Args>().clone();
    let blocks = crate::world_stream::GlobeBlocksNative::new(&args).unwrap();
    app.insert_resource(ocw_ui::globe_roads::GlobeBlockFetch(Box::new(blocks)));
    to_the_list(&mut app);
    (app, site, dir)
}

/// The road's point `x` m from its west end.
fn on_road(x: f64) -> (f64, f64) {
    earth::on_road(&earth::vaduz(), x)
}

fn rows(app: &App) -> Vec<String> {
    let m = &app.world().resource::<MenuState>().menu;
    m.all_rows().iter().map(|r| r.label.clone()).collect()
}

fn second(app: &App, row: &str) -> (String, bool) {
    let v = view(app);
    let i = v.items.iter().position(|r| r == row).expect("the row");
    let l = &v.list.as_ref().expect("the narrow list")[i];
    (l.second.clone(), l.grey)
}

fn card_page(app: &App) -> bool {
    page(app) == Some(Page::Sub(Sub::PlaceCard))
}

/// The page with its list there.
fn open_page(app: &mut App, hand: &mut Driver) {
    assert!(hand.pick(app, "Where to ride"));
    until(app, "the map's list", |w| {
        w.resource::<ocw_ui::world_list::StreamedWorldsMenu>()
            .0
            .globe_worlds()
            .len()
            == 1
    });
    frames(app, 4);
}

/// A point pressed on the globe.
fn press(app: &mut App, at: (f64, f64)) {
    app.world_mut().resource_mut::<GlobeView>().picks.push(at);
    frames(app, 4);
}

/// What the strip said while the ride loaded.
fn rides(app: &mut App) -> Vec<String> {
    let mut said = Vec::new();
    for _ in 0..6000 {
        app.update();
        if let Some(p) = &app.world().resource::<Pending>().0 {
            said.push(p.place.clone());
        }
        if riding(app.world()) {
            said.dedup();
            return said;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!(
        "no ride: {:?}\n{}",
        view(app).text,
        app.world()
            .resource::<ocw_render::console::ConsoleState>()
            .log()
            .join("\n")
    );
}

fn here(app: &App) -> (f64, f64) {
    ocw_ui::places::here(app.world()).expect("on the road")
}

/// The metres left of the route ridden.
fn to_go(app: &App) -> f64 {
    let c = &app.world().resource::<crate::connection::ClientState>().0;
    c.route_to_go_m().expect("on a route")
}

/// From the list a free ride at a listed place is three presses on every
/// device; the strip names the place.
#[test]
fn a_free_ride_is_three_presses_on_every_device() {
    for via in [Via::Keys, Via::Pad, Via::Touch] {
        let (mut app, _site, dir) = room(&format!("where-free-{via:?}"));
        let mut hand = Driver::new(&mut app, via);
        open_page(&mut app, &mut hand);
        assert_eq!(
            rows(&app)[0],
            "Search",
            "{via:?}: the list, not Change world"
        );
        assert_eq!(rows(&app).len(), 6, "{:?}", rows(&app));
        assert!(hand.pick(&mut app, "Vaduz"), "{via:?}");
        frames(&mut app, 3);
        assert!(card_page(&app));
        let v = view(&app);
        assert_eq!(v.title, "Vaduz");
        assert_eq!(v.items, ["Ride", "Route", "With", "Back"]);
        assert_eq!(v.focused, 0);
        assert_eq!(second(&app, "Ride"), ("a free ride, alone".into(), false));
        assert_eq!(second(&app, "Route").0, "none (1 near here)");
        assert!(hand.pick(&mut app, "Ride"), "{via:?}");
        assert_eq!(rides(&mut app), ["Vaduz"], "{via:?}");
        let vaduz = (47.141, 9.521);
        assert!(distance_km(here(&app), vaduz) < 3.0);
        // It is the first of the last places now.
        assert_eq!(ocw_ui::places::recent(app.world())[0].name, "Vaduz");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// With a route: chosen on its page, drawn on the globe, and the ride is on
/// it; the strip has its name. *No route* takes it away again.
#[test]
fn a_route_is_chosen_drawn_and_ridden() {
    for via in [Via::Keys, Via::Pad, Via::Touch] {
        let (mut app, _site, dir) = room(&format!("where-route-{via:?}"));
        let mut hand = Driver::new(&mut app, via);
        open_page(&mut app, &mut hand);
        assert!(hand.pick(&mut app, "Vaduz"));
        frames(&mut app, 3);
        let choose = |app: &mut App, hand: &mut Driver, row: &str| {
            assert!(hand.pick(app, "Route"), "{via:?}");
            frames(app, 3);
            assert_eq!(page(app), Some(Page::Sub(Sub::PlaceRoutes)));
            assert_eq!(rows(app), ["No route", ROUTE]);
            assert!(hand.pick(app, row));
            frames(app, 3);
            assert!(card_page(app), "{via:?}: back on the card");
        };
        choose(&mut app, &mut hand, ROUTE);
        assert_eq!(second(&app, "Route").0, ROUTE);
        until(&mut app, "the route on the globe", |w| {
            w.resource::<GlobeMarks>().route.len() > 10
        });
        let line = app.world().resource::<GlobeMarks>().route.clone();
        let start = on_road(made_up::ROAD_X.0);
        assert!(distance_km((line[0][0], line[0][1]), start) < 0.1);
        choose(&mut app, &mut hand, "No route");
        assert!(app.world().resource::<GlobeMarks>().route.is_empty());
        choose(&mut app, &mut hand, ROUTE);
        assert!(hand.pick(&mut app, "Ride"));
        assert_eq!(rides(&mut app), [ROUTE]);
        let km = to_go(&app) / 1000.0;
        assert!((6.0..7.0).contains(&km), "{km} km");
        assert!(distance_km(here(&app), start) < 0.3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Any point of the globe: pressed it opens its card, from there and from a
/// card of another place; one without a map or a road says why and does not
/// ride.
#[test]
fn a_point_of_the_globe_opens_its_card() {
    let (mut app, _site, dir) = room("where-point");
    let mut hand = Driver::new(&mut app, Via::Keys);
    open_page(&mut app, &mut hand);
    let at = on_road(9_000.0);
    press(&mut app, at);
    assert!(card_page(&app));
    assert_eq!(second(&app, "Ride"), ("a free ride, alone".into(), false));
    // Another one from the card, far out at sea.
    press(&mut app, (0.0, -30.0));
    assert!(card_page(&app));
    let (why, grey) = second(&app, "Ride");
    assert_eq!((why.as_str(), grey), ("no map here yet", true));
    assert_eq!(second(&app, "Route"), ("No routes here yet".into(), true));
    hand.pick(&mut app, "Ride");
    frames(&mut app, 5);
    assert!(card_page(&app));
    no_ride(&app);
    press(&mut app, at);
    assert!(hand.select(&mut app, 0));
    let said = rides(&mut app);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        !said[0].contains("map") && !said[0].contains("://"),
        "{said:?}"
    );
    assert!(distance_km(here(&app), at) < 0.3);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Tab and Y give the globe the keys on a card too: *Enter* takes the point
/// under the crosshair, and the list has the keys again.
#[test]
fn the_globe_by_keys_is_four_presses() {
    let (mut app, _site, dir) = room("where-keys");
    let mut hand = Driver::new(&mut app, Via::Keys);
    open_page(&mut app, &mut hand);
    app.world_mut().resource_mut::<GlobeView>().keys = true;
    press(&mut app, on_road(5_000.0));
    assert!(!app.world().resource::<GlobeView>().keys);
    assert!(card_page(&app));
    assert_eq!(view(&app).focused, 0, "Enter rides");
    let _ = std::fs::remove_dir_all(&dir);
}

fn gpx(name: &str, from_m: f64, to_m: f64) -> String {
    let pts: String = (0..=200)
        .map(|i| {
            let x = from_m + (to_m - from_m) * f64::from(i) / 200.0;
            let (lat, lon) = on_road(x);
            let ele = 420.0 + x * 0.01;
            format!("<trkpt lat=\"{lat:.7}\" lon=\"{lon:.7}\"><ele>{ele:.1}</ele></trkpt>\n")
        })
        .collect();
    format!(
        "<?xml version=\"1.0\"?>\n<gpx version=\"1.1\" creator=\"Made-up watch\"><trk><name>{name}</name><trkseg>{pts}</trkseg></trk></gpx>"
    )
}

/// The rider's own GPX file stands after the map's routes, is drawn from its
/// own points, and is matched to the map each time: also to a newer map
/// whose roads are cut otherwise.
#[test]
fn an_own_gpx_file_is_ridden_on_a_changed_map_too() {
    let (mut app, _site, dir) = room("where-gpx");
    let file = dir.join("routes/bea.gpx");
    std::fs::write(&file, gpx("Bea's <b>evening</b>", 4_000.0, 16_000.0)).unwrap();
    std::fs::write(dir.join("routes/broken.gpx"), "not a track").unwrap();
    for changed in [false, true] {
        if changed {
            // The same road in other pieces.
            let mut pkg = made_up::package(730.0, 5_000);
            pkg.name = "Made-up Vaduz strip".into();
            pkg.time_zone = Some("Europe/Vaduz".into());
            earth::merge(
                &dir.join("site/worlds/earth"),
                "vaduz",
                &pkg,
                ocw_worldstore::now_unix_s() - 5,
            );
            run(&mut app, &["ride.end room --yes"]);
            until(&mut app, "the room", ocw_ui::room::in_room);
            until(&mut app, "its list", |w| {
                w.resource::<MenuState>().menu.page() == Some(Page::Room)
            });
            run(&mut app, &["world.list-refresh"]);
        }
        let mut hand = Driver::new(&mut app, Via::Keys);
        open_page(&mut app, &mut hand);
        press(&mut app, on_road(5_000.0));
        until(&mut app, "the file", |w| {
            !ocw_ui::where_to_ride::now(w).own.is_empty()
        });
        assert!(hand.pick(&mut app, "Route"));
        frames(&mut app, 3);
        let own = rows(&app).pop().unwrap();
        assert!(own.starts_with("Bea's"), "{own}");
        let (says, _) = second(&app, &own);
        assert!(says.starts_with("your GPX, 12 km, +1"), "{says}");
        assert!(hand.pick(&mut app, &own));
        frames(&mut app, 3);
        assert_eq!(app.world().resource::<GlobeMarks>().route.len(), 201);
        assert!(hand.pick(&mut app, "Ride"));
        rides(&mut app);
        let km = distance_km(here(&app), on_road(4_000.0));
        assert!(km < 0.3, "changed {changed}: {km} km from its start");
        let len = to_go(&app);
        assert!((len - 12_000.0).abs() < 200.0, "{len} m");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// *With*: alone, and hosting here; hosting plans the place and leads to its
/// summary. Without an open room there is no *Others*.
#[test]
fn with_hosts_a_ride_at_the_place() {
    let (mut app, _site, dir) = room("where-host");
    let mut hand = Driver::new(&mut app, Via::Keys);
    open_page(&mut app, &mut hand);
    assert!(hand.pick(&mut app, "Vaduz"));
    frames(&mut app, 3);
    assert_eq!(second(&app, "With").0, "alone");
    assert!(hand.pick(&mut app, "With"));
    frames(&mut app, 3);
    assert_eq!(second(&app, "With").0, "host a ride here");
    let chosen = app.world().resource::<WhereState>().chosen.clone().unwrap();
    assert_eq!(chosen.with, With::Host);
    assert!(hand.pick(&mut app, "Set up the ride"));
    frames(&mut app, 3);
    assert_eq!(page(&app), Some(Page::Sub(Sub::HostSummary)));
    let shown = view(&app).items.join("\n");
    assert!(
        shown.contains("Vaduz") && shown.contains("free ride"),
        "{shown}"
    );
    hand.back(&mut app);
    frames(&mut app, 2);
    assert!(card_page(&app), "one Back to the card");
    let plan = &app.world().resource::<crate::ride::host::HostPlanState>().0;
    let at = plan.here.as_ref().unwrap();
    assert!(at.spec.contains("/earth/versions/"), "{}", at.spec);
    // A world of the wizard takes its place.
    run(&mut app, &["host.plan world 0"]);
    let plan = &app.world().resource::<crate::ride::host::HostPlanState>().0;
    assert_eq!(plan.here, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Without the map server: the page says so and has the built-in test route,
/// which rides; a place that is not on this device says why.
#[test]
fn offline_there_is_the_test_route() {
    for via in [Via::Keys, Via::Pad, Via::Touch] {
        let dir = temp(&format!("where-offline-{via:?}"));
        let mut app = app_with(&dir, &["--start-room"]);
        app.insert_resource(ocw_ui::world_list::offline_source(
            "http://127.0.0.1:1/worlds/catalogue.json",
            |_, _, _| Err("offline".into()),
        ));
        to_the_list(&mut app);
        let mut hand = Driver::new(&mut app, via);
        assert!(hand.pick(&mut app, "Where to ride"));
        until(&mut app, "offline", |w| {
            ocw_ui::where_to_ride::now(w).offline
        });
        frames(&mut app, 3);
        assert!(view(&app).status.starts_with("Offline"), "{via:?}");
        assert_eq!(
            rows(&app),
            ["Search", "Test route", "More places", "Try again"]
        );
        press(&mut app, on_road(5_000.0));
        assert_eq!(second(&app, "Ride"), ("not on this device".into(), true));
        // Back from the point's card is the list, not the room.
        hand.back(&mut app);
        frames(&mut app, 2);
        assert_eq!(page(&app), Some(Page::Sub(Sub::Worlds)));
        let before = (page(&app), rows(&app), view(&app).items);
        assert!(hand.pick(&mut app, "Test route"), "{via:?}: {before:?}");
        rides(&mut app);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// *Ride* that can be pressed only now, because the map server answered,
/// takes no press that was meant for something else.
#[test]
fn a_ride_that_comes_by_itself_waits_a_moment() {
    let (mut app, site, dir) = room("where-quiet");
    app.insert_resource(ocw_ui::world_list::offline_source(
        "http://127.0.0.1:1/worlds/catalogue.json",
        |_, _, _| Err("offline".into()),
    ));
    run(&mut app, &["world.list-refresh"]);
    let mut hand = Driver::new(&mut app, Via::Keys);
    assert!(hand.pick(&mut app, "Where to ride"));
    until(&mut app, "offline", |w| {
        ocw_ui::where_to_ride::now(w).offline
    });
    press(&mut app, on_road(5_000.0));
    assert!(second(&app, "Ride").1, "grey");
    let list = list_of(&app, &site.url());
    app.insert_resource(list);
    run(&mut app, &["world.list-refresh"]);
    until(&mut app, "the map", |w| {
        ocw_ui::where_to_ride::now(w).ride_now().is_ok()
    });
    assert!(hand.select(&mut app, 0));
    frames(&mut app, 3);
    assert!(app.world().resource::<Pending>().0.is_none(), "at once");
    frames(&mut app, 40);
    assert!(hand.select(&mut app, 0));
    rides(&mut app);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A route whose load fails: why, in the room.
#[test]
fn a_failed_load_says_why_in_the_room() {
    let (mut app, _site, dir) = room("where-fails");
    let mut hand = Driver::new(&mut app, Via::Keys);
    open_page(&mut app, &mut hand);
    assert!(hand.pick(&mut app, "Vaduz"));
    frames(&mut app, 3);
    // The site loses its files.
    std::fs::rename(dir.join("site/worlds"), dir.join("site/gone")).unwrap();
    assert!(hand.pick(&mut app, "Ride"));
    until(&mut app, "the reason", |w| {
        w.resource::<MenuView>().title.contains("did not start")
    });
    assert!(ocw_ui::room::in_room(app.world()));
    let text = view(&app).text.join(" ");
    assert!(text.len() > 10, "{text}");
    no_ride(&app);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The globe on the wall is the row: a click opens the page, and both of the
/// wall's things are in the window beside each other.
#[test]
fn the_globe_on_the_wall_is_the_row() {
    let (mut app, _site, dir) = room("where-wall");
    frames(&mut app, 120);
    let v = view(&app);
    let names: Vec<&str> = v.things.iter().map(|t| v.items[t.item].as_str()).collect();
    assert_eq!(names, ["Where to ride", "Open rooms"]);
    let (globe, board) = (v.things[0].rect, v.things[1].rect);
    assert!(
        globe[0] > board[2] || globe[2] < board[0],
        "{globe:?} {board:?}"
    );
    app.world_mut()
        .resource_mut::<MenuPointer>()
        .0
        .push(MenuPointerEvent::Click(v.things[0].item));
    frames(&mut app, 3);
    assert_eq!(page(&app), Some(Page::Sub(Sub::Worlds)));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every page fits its window from 4:3 to 21:9 and narrower ones, with the
/// longest names; the list keeps to one page.
#[test]
fn the_pages_fit_every_window() {
    use ocw_render::menu::{PANEL_MAX_VH, page_height_vh};
    let (mut app, _site, dir) = room("where-fits");
    let mut hand = Driver::new(&mut app, Via::Keys);
    open_page(&mut app, &mut hand);
    let fits = |app: &App| {
        let v = view(app);
        assert!(v.items.len() <= 7, "{:?}", v.items);
        for aspect in [0.5, 1.0, 4.0 / 3.0, 16.0 / 9.0, 21.0 / 9.0] {
            let h = page_height_vh(&v, aspect, v.text.len());
            assert!(h <= PANEL_MAX_VH, "{} {aspect}: {h} vh", v.title);
        }
    };
    fits(&app);
    for p in [Sub::PlacesMore, Sub::Worlds] {
        app.world_mut()
            .resource_mut::<MenuState>()
            .queue(Action::OpenSub(p));
        frames(&mut app, 3);
        fits(&app);
    }
    run(
        &mut app,
        &["place.card \"The longest name anybody ever gave to a place\" 47.14 9.52"],
    );
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::OpenSub(Sub::PlaceCard));
    frames(&mut app, 3);
    fits(&app);
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::OpenSub(Sub::PlaceRoutes));
    frames(&mut app, 3);
    fits(&app);
    // A narrow window has no globe, and no word of it.
    let narrow = Window {
        resolution: (800, 1080).into(),
        ..default()
    };
    app.world_mut().spawn((narrow, bevy::window::PrimaryWindow));
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::OpenSub(Sub::Worlds));
    frames(&mut app, 3);
    let v = view(&app);
    assert!(!app.world().resource::<GlobeView>().shown);
    let says = format!("{} {}", v.status, v.hint);
    assert!(!says.contains("globe"), "{says}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Spec 3.2.8 *Loading*: the strip has the name of what the rider chose from
/// its first moment on - never "the streamed world" -, also of a room.
#[test]
fn the_strip_names_what_is_loaded() {
    use crate::ride::streamed::strip_label;
    let (mut app, _site, dir) = room("strip");
    let list = app.world().resource::<StreamedWorldsMenu>().0.clone();
    let spec = list.globe_worlds()[0].spec.clone();
    let free = |lat, lon| RideChoice::World {
        world: spec.clone(),
        mode: WorldMode::FreeRide {
            start: Some(StartAt::LatLon(lat, lon)),
        },
    };
    // Vaduz of the featured places.
    let named = strip_label(app.world(), &free(47.1410, 9.5209), false).unwrap();
    assert_eq!(named, "Vaduz");
    let other = strip_label(app.world(), &free(47.16, 9.53), false).unwrap();
    assert!(
        !other.contains("streamed") && !other.contains("http"),
        "{other}"
    );
    let route = RideChoice::World {
        world: spec.clone(),
        mode: WorldMode::Route("Musterrunde".into()),
    };
    assert_eq!(
        strip_label(app.world(), &route, false).as_deref(),
        Some("Musterrunde")
    );
    // A room by its name, not by its place.
    app.insert_resource(crate::ride::again::JoinedPublic(None));
    let joins = strip_label(app.world(), &free(47.1410, 9.5209), true).unwrap();
    assert_ne!(joins, "Vaduz");
    assert!(
        !joins.contains("streamed") && !joins.contains("http"),
        "{joins}"
    );
    let _ = std::fs::remove_dir_all(dir);
}
