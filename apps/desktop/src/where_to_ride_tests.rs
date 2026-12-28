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
use crate::open_rooms_tests::{info, room as a_room, serve};
use crate::ride::choice::{RideChoice, WorldMode};
use crate::ride::tests::list_of;
use crate::ride::{Pending, RoutesDirFor};
use crate::room_list_tests::{frames, page, riding, to_the_list, until, view};
use crate::room_tests::{no_ride, run};
use crate::there_and_back_tests::in_sight;
use crate::walk_tests::{app_built, app_with, temp};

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
    let app = app_with(&dir, &["--start-room"]);
    room_of(app, dir)
}

/// [`room`] of an app just made with `dir`.
fn room_of(mut app: App, dir: std::path::PathBuf) -> (App, RangeServer, std::path::PathBuf) {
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

/// Vaduz of the featured places.
const VADUZ: (f64, f64) = (47.141, 9.521);

/// The start point on the globe.
fn marked(app: &App) -> (f64, f64) {
    app.world().resource::<GlobeMarks>().pick.expect("a point")
}

fn route_on_globe(app: &App) -> bool {
    !app.world().resource::<GlobeMarks>().route.is_empty()
}

/// From the open list: the card of Vaduz with the map's route on it, drawn.
fn vaduz_with_the_route(app: &mut App, hand: &mut Driver) {
    assert!(hand.pick(app, "Vaduz"));
    frames(app, 3);
    assert!(hand.pick(app, "Route"));
    frames(app, 3);
    assert!(hand.pick(app, ROUTE));
    until(app, "the route on the globe", |w| {
        w.resource::<GlobeMarks>().route.len() > 10
    });
    assert!(card_page(app));
}

/// Back in the room with its list after a ride.
fn end_ride(app: &mut App) {
    run(app, &["ride.end room --yes"]);
    until(app, "the room", |w| {
        ocw_ui::room::in_room(w) && w.resource::<MenuState>().menu.page() == Some(Page::Room)
    });
    frames(app, 16);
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
        assert!(distance_km(here(&app), VADUZ) < 3.0);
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
        // The start point and the globe's line are the route's.
        assert!(distance_km(marked(&app), start) < 0.1, "{via:?}");
        choose(&mut app, &mut hand, "No route");
        assert!(app.world().resource::<GlobeMarks>().route.is_empty());
        assert!(distance_km(marked(&app), VADUZ) < 0.1, "{via:?}");
        choose(&mut app, &mut hand, ROUTE);
        assert!(hand.pick(&mut app, "Ride"));
        assert_eq!(rides(&mut app), [ROUTE]);
        let km = to_go(&app) / 1000.0;
        assert!((6.0..7.0).contains(&km), "{km} km");
        assert!(distance_km(here(&app), start) < 0.3);
        // It counts as a ride at the place, and the globe forgot the line.
        assert_eq!(ocw_ui::places::recent(app.world())[0].name, "Vaduz");
        assert!(app.world().resource::<GlobeMarks>().route.is_empty());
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
        // The others need the file too: not hosted without importing it.
        assert!(hand.pick(&mut app, "With"));
        frames(&mut app, 3);
        assert_eq!(second(&app, "With").0, "host a ride here");
        let set_up = second(&app, "Set up the ride");
        assert_eq!(set_up, ("import it in Host a ride".into(), true));
        hand.pick(&mut app, "Set up the ride");
        frames(&mut app, 3);
        assert!(card_page(&app));
        assert!(hand.pick(&mut app, "With"));
        // (*Ride* takes no press just when it comes.)
        frames(&mut app, 40);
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

/// The globe on the wall is the row: a click opens the page, and the
/// wall's things are in the window beside each other.
#[test]
fn the_globe_on_the_wall_is_the_row() {
    let (mut app, _site, dir) = room("where-wall");
    frames(&mut app, 120);
    let v = view(&app);
    let names: Vec<&str> = v.things.iter().map(|t| v.items[t.item].as_str()).collect();
    assert_eq!(names, ["Where to ride", "Open rooms", "Planned rides"]);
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

/// A room of the public server on the earth, near Vaduz.
fn earth_room(id: &str, title: &str, riders: usize, full: bool) -> serde_json::Value {
    let mut r = a_room(id, title, riders, full);
    r["earth_version"] = "2026.12.21.3".into();
    r
}

/// *With others*: the room that was chosen stays the chosen one when another
/// gets fuller, says so when it closes or fills up, and is the one joined,
/// after four presses.
#[test]
fn others_are_the_room_that_was_chosen() {
    let (mut app, _site, dir) = room("where-others");
    let friends = |n, full| earth_room("friends", "Friends", n, full);
    let strangers = |n| earth_room("strangers", "Strangers", n, false);
    let server = serve(&mut app, info(&[friends(3, false), strangers(2)]));
    let ask = |app: &mut App| run(app, &["room.ask"]);
    ask(&mut app);
    let mut hand = Driver::new(&mut app, Via::Keys);
    open_page(&mut app, &mut hand);
    assert!(hand.pick(&mut app, "Vaduz"));
    frames(&mut app, 3);
    assert_eq!(second(&app, "With").0, "alone (or Friends)");
    assert!(hand.pick(&mut app, "With"));
    frames(&mut app, 3);
    assert_eq!(second(&app, "With").0, "Friends, 3 riders");
    assert_eq!(second(&app, "Ride"), ("with the others".into(), false));
    server.now(info(&[friends(3, false), strangers(9)]));
    ask(&mut app);
    frames(&mut app, 3);
    assert_eq!(second(&app, "With").0, "Friends, 3 riders");
    for (rooms, why) in [
        (vec![strangers(9)], "the room has closed"),
        (
            vec![friends(40, true), strangers(9)],
            "the room is full now",
        ),
    ] {
        server.now(info(&rooms));
        ask(&mut app);
        frames(&mut app, 3);
        assert_eq!(second(&app, "With").0, why);
        assert_eq!(second(&app, "Ride"), (why.into(), true));
        hand.pick(&mut app, "Ride");
        frames(&mut app, 3);
        assert!(card_page(&app), "it joins nobody");
    }
    no_ride(&app);
    assert!(!server.urls().iter().any(|u| u.contains("room=")));
    // Open again; *Ride* takes its press a moment later.
    server.now(info(&[friends(3, false), strangers(9)]));
    ask(&mut app);
    frames(&mut app, 45);
    assert!(hand.pick(&mut app, "Ride"));
    frames(&mut app, 5);
    let joined: Vec<String> = server
        .urls()
        .into_iter()
        .filter(|u| u.contains("room="))
        .collect();
    assert!(!joined.is_empty(), "{:?}", server.urls());
    assert!(joined.iter().all(|u| u.contains("friends")), "{joined:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The rooms at a place are free rides: a route sets *With* back to alone.
#[test]
fn a_route_is_not_ridden_in_the_others_room() {
    let (mut app, _site, dir) = room("where-others-route");
    serve(
        &mut app,
        info(&[earth_room("friends", "Friends", 3, false)]),
    );
    run(&mut app, &["room.ask"]);
    let mut hand = Driver::new(&mut app, Via::Keys);
    open_page(&mut app, &mut hand);
    assert!(hand.pick(&mut app, "Vaduz"));
    frames(&mut app, 3);
    assert!(hand.pick(&mut app, "With"));
    frames(&mut app, 3);
    assert_eq!(second(&app, "With").0, "Friends, 3 riders");
    assert!(hand.pick(&mut app, "Route"));
    frames(&mut app, 3);
    assert!(hand.pick(&mut app, ROUTE));
    frames(&mut app, 3);
    assert_eq!(second(&app, "With").0, "alone");
    assert_eq!(second(&app, "Ride").0, "Strip climb, alone");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The route on the globe belongs to its card: gone with *Back* to the list,
/// with another place, and in the ride - also when the question about the
/// trainer lay over the card as the ride began.
#[test]
fn the_route_leaves_the_globe_with_its_card() {
    let dir = temp("where-route-leaves");
    let mut app = app_built(&dir, &["--start-room"], |_| ());
    app.add_plugins(ocw_ui::start_cover::StartCoverPlugin);
    let (mut app, _site, dir) = room_of(app, dir);
    let mut hand = Driver::new(&mut app, Via::Keys);
    open_page(&mut app, &mut hand);
    vaduz_with_the_route(&mut app, &mut hand);
    // Another point: its card has no route.
    press(&mut app, on_road(20_000.0));
    assert!(card_page(&app) && !route_on_globe(&app));
    assert!(!second(&app, "Route").0.contains(ROUTE));
    hand.back(&mut app);
    frames(&mut app, 3);
    vaduz_with_the_route(&mut app, &mut hand);
    hand.back(&mut app);
    frames(&mut app, 3);
    assert_eq!(page(&app), Some(Page::Sub(Sub::Worlds)));
    assert!(!route_on_globe(&app), "on the list");
    vaduz_with_the_route(&mut app, &mut hand);
    assert!(hand.pick(&mut app, "Ride"));
    frames(&mut app, 3);
    assert_eq!(page(&app), Some(Page::NoTrainer));
    // Not yet: the card is still there under the question.
    assert!(route_on_globe(&app));
    hand.back(&mut app);
    frames(&mut app, 3);
    assert!(card_page(&app) && route_on_globe(&app));
    assert!(hand.pick(&mut app, "Ride"));
    assert!(hand.pick(&mut app, "Ride with the test rider"));
    until(&mut app, "the ride", in_sight);
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::OpenSub(Sub::Worlds));
    frames(&mut app, 5);
    assert_eq!(page(&app), Some(Page::Sub(Sub::Worlds)));
    assert!(!route_on_globe(&app), "in the ride");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The globe goes to the place that keeps the focus, not to every row
/// passed.
#[test]
fn the_globe_follows_the_place_with_the_focus() {
    let (mut app, _site, dir) = room("where-follows");
    let mut hand = Driver::new(&mut app, Via::Keys);
    open_page(&mut app, &mut hand);
    let at = rows(&app).iter().position(|r| r == "Vaduz").expect("Vaduz");
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::Hover(at));
    let pick = |app: &App| app.world().resource::<GlobeMarks>().pick;
    let there = |p: Option<(f64, f64)>| p.is_some_and(|p| distance_km(p, VADUZ) < 0.1);
    let flight = |app: &mut App| {
        let mut v = app.world_mut().resource_mut::<GlobeView>();
        v.globe.flight.take()
    };
    flight(&mut app);
    frames(&mut app, 5);
    assert!(!there(pick(&app)), "at once");
    assert!(flight(&mut app).is_none());
    frames(&mut app, 200);
    assert!(there(pick(&app)));
    assert!(flight(&mut app).is_some(), "the camera goes there");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Offline rides what this device keeps: the place and the route ridden with
/// the network a moment before, from the list and its card; another place
/// says that it is not here. A finished download alone, which holds none of
/// the map's own files, makes no ride golden.
#[test]
fn offline_rides_what_was_ridden_here_before() {
    use ocw_worldstore::regions::{Command, RegionDownloader, RegionStatus, State, Status};
    struct Finished;
    impl RegionDownloader for Finished {
        fn send(&self, _: Command) {}
        fn status(&self) -> Status {
            Status {
                regions: vec![RegionStatus {
                    id: "area:made-up".into(),
                    name: "Made-up area".into(),
                    state: Some(State::Done),
                    ..Default::default()
                }],
                ..Default::default()
            }
        }
    }
    let (mut app, site, dir) = room("where-kept");
    app.insert_resource(ocw_ui::regions::RegionDownloads::with(Box::new(Finished)));
    let mut hand = Driver::new(&mut app, Via::Keys);
    open_page(&mut app, &mut hand);
    assert!(hand.pick(&mut app, "Vaduz"));
    frames(&mut app, 3);
    assert!(hand.pick(&mut app, "Ride"));
    rides(&mut app);
    // (The tiles round the start are here once the ride is.)
    end_ride(&mut app);
    site.set_down(true);
    run(&mut app, &["world.list-refresh"]);
    let offline = |app: &mut App, hand: &mut Driver| {
        if page(app) == Some(Page::Room) {
            assert!(hand.pick(app, "Where to ride"));
        }
        until(app, "offline, with Vaduz", |w| {
            let i = ocw_ui::where_to_ride::now(w);
            i.offline && i.rows(Sub::Worlds).iter().any(|r| r.label == "Vaduz")
        });
        frames(app, 3);
    };
    offline(&mut app, &mut hand);
    let listed = ["Search", "Vaduz", "Test route", "More places", "Try again"];
    assert_eq!(rows(&app), listed);
    // A point far along the same map.
    press(&mut app, on_road(45_000.0));
    until(&mut app, "looked for", |w| {
        ocw_ui::where_to_ride::now(w).ride_now() == Err("not on this device")
    });
    frames(&mut app, 2);
    assert_eq!(second(&app, "Ride"), ("not on this device".into(), true));
    hand.back(&mut app);
    frames(&mut app, 3);
    // The place rides; its route needs roads that were never read.
    assert!(hand.pick(&mut app, "Vaduz"));
    frames(&mut app, 40);
    assert_eq!(second(&app, "Ride"), ("a free ride, alone".into(), false));
    let route = |app: &mut App, hand: &mut Driver| {
        assert!(hand.pick(app, "Route"));
        frames(app, 3);
        assert!(hand.pick(app, ROUTE));
        until(app, "looked for", |w| {
            ocw_ui::where_to_ride::now(w).ride_now() != Err("looking on this device ...")
        });
        frames(app, 40);
        second(app, "Ride")
    };
    let says = route(&mut app, &mut hand);
    assert_eq!(says, ("not on this device".into(), true));
    assert!(hand.pick(&mut app, "Route"));
    frames(&mut app, 3);
    assert!(hand.pick(&mut app, "No route"));
    frames(&mut app, 40);
    assert!(hand.pick(&mut app, "Ride"));
    rides(&mut app);
    assert!(distance_km(here(&app), VADUZ) < 3.0);
    // The network is back: the route is ridden once, then without it.
    end_ride(&mut app);
    site.set_down(false);
    run(&mut app, &["world.list-refresh"]);
    open_page(&mut app, &mut hand);
    until(&mut app, "the map server", |w| {
        !ocw_ui::where_to_ride::now(w).offline
    });
    vaduz_with_the_route(&mut app, &mut hand);
    frames(&mut app, 40);
    assert!(hand.pick(&mut app, "Ride"));
    assert_eq!(rides(&mut app), [ROUTE]);
    end_ride(&mut app);
    drop(site);
    run(&mut app, &["world.list-refresh"]);
    offline(&mut app, &mut hand);
    assert!(hand.pick(&mut app, "Vaduz"));
    frames(&mut app, 3);
    let says = route(&mut app, &mut hand);
    assert_eq!(says, ("Strip climb, alone".into(), false));
    assert!(hand.pick(&mut app, "Ride"));
    assert_eq!(rides(&mut app), [ROUTE]);
    assert!(to_go(&app) > 6000.0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// With the public server switched off the room asks for no list by itself;
/// the page asks when the rider opens it.
#[test]
fn the_room_asks_for_the_maps_only_with_the_public_server_on() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = temp("where-switched-off");
    let mut app = app_with(&dir, &["--start-room"]);
    let asked = Arc::new(AtomicUsize::new(0));
    let mut source =
        ocw_ui::world_list::offline_source("http://127.0.0.1:1/", |_, _, _| Err("offline".into()));
    let (fetch, n) = (source.fetch.clone(), asked.clone());
    source.fetch = Arc::new(move |url, inbox| {
        n.fetch_add(1, Ordering::Relaxed);
        fetch(url, inbox);
    });
    app.insert_resource(source);
    run(&mut app, &["set net.public_server off"]);
    to_the_list(&mut app);
    frames(&mut app, 50);
    assert_eq!(asked.load(Ordering::Relaxed), 0);
    run(&mut app, &["set net.public_server default"]);
    frames(&mut app, 5);
    assert_eq!(asked.load(Ordering::Relaxed), 1, "switched on");
    run(&mut app, &["set net.public_server off"]);
    let mut hand = Driver::new(&mut app, Via::Keys);
    app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
        std::time::Duration::from_millis(250),
    ));
    frames(&mut app, 40);
    assert_eq!(asked.load(Ordering::Relaxed), 1);
    assert!(hand.pick(&mut app, "Where to ride"));
    frames(&mut app, 3);
    assert_eq!(asked.load(Ordering::Relaxed), 2, "the page");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Counts the app's loads, which are otherwise its own.
fn counted(app: &mut App) -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
    let n = std::sync::Arc::<std::sync::atomic::AtomicUsize>::default();
    let c = n.clone();
    app.insert_resource(crate::ride::LoaderFor(std::sync::Arc::new(
        move |args: &Args| {
            c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            crate::ride::setup::build(args)
        },
    )));
    n
}

/// Runs the app for `s` real seconds.
fn wait(app: &mut App, s: f64) {
    let t = std::time::Instant::now();
    while t.elapsed().as_secs_f64() < s {
        frames(app, 1);
    }
}

/// The bytes of roads and tiles the map server sent (a list too long is
/// asked for and dropped unread: the server counts it whole).
fn sent(site: &RangeServer) -> u64 {
    (site.log().iter())
        .filter(|l| !l.path.ends_with(".json") && !l.path.ends_with("latest"))
        .map(|l| l.bytes)
        .sum()
}

/// Spec 3.2.8 stage 10: with a card open the app fetches no more than it
/// may, tiles and all; what is missing then waits for the press, which
/// goes on with the same load instead of failing.
#[test]
fn a_card_fetches_only_so_much_before_the_press() {
    use crate::ride::ahead::{Ahead, LoadsAhead};
    use std::sync::atomic::Ordering::SeqCst;
    let state = |w: &World| w.resource::<Ahead>().state();
    // What the ride needs, and what the card itself reads.
    let cost = |name: &str, may: Option<u64>| {
        let (mut app, site, dir) = room(name);
        let loads = counted(&mut app);
        let mut hand = Driver::new(&mut app, Via::Keys);
        open_page(&mut app, &mut hand);
        assert!(hand.pick(&mut app, "Vaduz"));
        wait(&mut app, 1.5);
        let card = sent(&site);
        if let Some(b) = may {
            app.world_mut().resource_mut::<Ahead>().may_fetch(b);
        }
        app.insert_resource(LoadsAhead);
        if may.is_none() {
            until(&mut app, "the prepared ride", |w| state(w).1);
        } else {
            until(&mut app, "a load", |w| state(w).0);
            wait(&mut app, 2.0);
            assert_eq!(state(app.world()), (true, false), "it waits");
        }
        let bytes = sent(&site) - card;
        assert_eq!(loads.load(SeqCst), 1);
        if let Some(may) = may {
            // Another card has only what this one left: one budget. (The
            // card itself reads the roads round its point first.)
            app.world_mut().remove_resource::<LoadsAhead>();
            assert!(hand.pick(&mut app, "Back"));
            press(&mut app, on_road(9_000.0));
            wait(&mut app, 1.5);
            let card = sent(&site);
            app.insert_resource(LoadsAhead);
            until(&mut app, "the other card's load", |_| {
                loads.load(SeqCst) == 2
            });
            wait(&mut app, 2.0);
            let both = bytes + sent(&site) - card;
            assert!(both <= may, "{both} of {may} bytes for two cards");
        }
        let n = loads.load(SeqCst);
        run(&mut app, &["place.ride"]);
        assert_eq!(rides(&mut app).len(), 1);
        assert_eq!(loads.load(SeqCst), n, "the same load");
        let _ = std::fs::remove_dir_all(&dir);
        bytes
    };
    let whole = cost("ahead-whole", None);
    // In the roads, and in the tiles.
    for (name, part) in [("ahead-roads", 0.1), ("ahead-tiles", 0.8)] {
        let may = (whole as f64 * part) as u64;
        let bytes = cost(name, Some(may));
        assert!(
            bytes <= may,
            "{name}: {bytes} of {may} bytes ({whole} in all)"
        );
    }
}

/// `kept`, and the last ride with every setting: not one request to the map
/// server before the press, also when some of the ride's files are gone –
/// and the press fetches them.
#[test]
fn a_ride_read_from_the_kept_files_asks_the_server_for_nothing() {
    use crate::ride::ahead::{Ahead, LoadsAhead};
    let (mut app, site, dir) = room("ahead-kept");
    let mut hand = Driver::new(&mut app, Via::Keys);
    open_page(&mut app, &mut hand);
    assert!(hand.pick(&mut app, "Vaduz"));
    frames(&mut app, 3);
    run(&mut app, &["place.route \"Strip climb\""]);
    run(&mut app, &["place.ride"]);
    rides(&mut app);
    // (The route's corridor comes behind the ride.)
    wait(&mut app, 1.5);
    end_ride(&mut app);
    let cache = {
        let args = app.world().resource::<Args>();
        crate::worlds::load_options(args)
            .unwrap()
            .cache
            .root()
            .to_path_buf()
    };
    let kept: Vec<_> = crate::room_tests::files(&cache.join("stream"))
        .into_iter()
        .filter(|f| !f.ends_with(".meta") && !f.ends_with(".json"))
        .collect();
    assert!(kept.len() > 3, "{kept:?}");
    wait(&mut app, 1.0);
    let before = site.log().len();
    app.insert_resource(LoadsAhead);
    until(&mut app, "the last ride prepared", |w| {
        w.resource::<Ahead>().state().1
    });
    assert_eq!(site.log()[before..], [], "asked before the press");
    // All of it but the lists is gone: it waits, and asks for nothing.
    run(&mut app, &["set worlds.prepare off"]);
    frames(&mut app, 3);
    for f in &kept {
        std::fs::remove_file(f).unwrap();
    }
    run(&mut app, &["set worlds.prepare kept"]);
    until(&mut app, "a load", |w| w.resource::<Ahead>().state().0);
    wait(&mut app, 2.0);
    assert_eq!(app.world().resource::<Ahead>().state(), (true, false));
    assert_eq!(site.log()[before..], [], "asked before the press");
    run(&mut app, &["ride.again"]);
    rides(&mut app);
    assert!(site.log().len() > before);
    let _ = std::fs::remove_dir_all(&dir);
}
