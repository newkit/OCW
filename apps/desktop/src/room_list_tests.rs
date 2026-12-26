//! The start room's list (spec 3.2.8 stage 3) as the rider meets it: the
//! camera flight at the app's start, every row by every device, the trainer
//! question, *Ride again*, the bike ridden. Headless, with the desktop's
//! plugins ([`crate::walk_tests`]).

use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bevy::input::touch::{TouchInput, TouchPhase};
use bevy::prelude::*;
use ocw_client::menu::model::Page;
use ocw_client::menu::pages::Page as Sub;
use ocw_client::menu::room::{RoomRow, TrainerNow};
use ocw_devices::{DeviceEvent, DeviceHandle};
use ocw_render::RideView;
use ocw_render::console::ConsoleState;
use ocw_render::menu::MenuView;
use ocw_ui::menu::MenuState;
use ocw_ui::menu_walk::{Driver, Via};
use ocw_ui::room::RoomPages;
use ocw_ui::start_cover::StartCover;
use ocw_ui::workshop::WorkshopState;
use ocw_ui::workshop::camera::{START_FLIGHT_S, View};

use crate::connection::ClientState;
use crate::devices::DeviceIo;
use crate::room_tests::{no_ride, run};
use crate::walk_tests::{app_built, app_with, temp};

/// Updates until the flight at the start is over and the list is open.
pub(crate) fn to_the_list(app: &mut App) {
    for _ in 0..400 {
        if page(app) == Some(Page::Room) {
            return;
        }
        app.update();
    }
    panic!("no list in the room: {:?}", page(app));
}

fn page(app: &App) -> Option<Page> {
    app.world().resource::<MenuState>().menu.page()
}

fn view(app: &App) -> MenuView {
    app.world().resource::<MenuView>().clone()
}

fn camera(app: &App) -> (Option<View>, bool) {
    let s = app.world().resource::<WorkshopState>();
    let w = s.scene.as_ref();
    (
        w.map(|w| w.view()),
        w.is_some_and(|w| w.cam.on_start_flight()),
    )
}

fn frames(app: &mut App, n: usize) {
    for _ in 0..n {
        app.update();
    }
}

fn until(app: &mut App, what: &str, done: impl Fn(&World) -> bool) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(60) {
        app.update();
        if done(app.world()) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let log = app.world().resource::<ConsoleState>().log().join("\n");
    let v = app.world().resource::<RideView>();
    let power = app
        .world()
        .get_resource::<ClientState>()
        .map(|c| c.0.device_power_w());
    panic!(
        "not within 60 s: {what}\npage {:?}\n{}, {power:?} W\n{log}",
        page(app),
        v.status
    );
}

fn riding(w: &World) -> bool {
    !ocw_ui::room::in_room(w)
        && w.get_resource::<ClientState>()
            .is_some_and(|c| c.0.rider_id().is_some())
}

/// A plain start of the desktop (`--start-room`: the tests' app is a scripted
/// one) flies through the room for 4 s, ends looking at the wall, and only
/// then opens the list, with the rider's name over seven rows.
#[test]
fn the_app_opens_with_a_flight_to_the_wall_and_then_the_list() {
    let dir = temp("list-flight");
    let mut app = app_with(&dir, &["--start-room"]);
    let mut n = 5;
    while camera(&app).1 {
        assert_eq!(camera(&app).0, Some(View::Home));
        assert_eq!(page(&app), None, "the list over the flight");
        app.update();
        n += 1;
        assert!(n < 1000);
    }
    let s = n as f32 * 0.02;
    assert!((s - START_FLIGHT_S).abs() < 0.2, "{s} s");
    frames(&mut app, 3);
    assert_eq!(page(&app), Some(Page::Room));
    assert_eq!(camera(&app).0, Some(View::Home));
    let v = view(&app);
    assert_eq!(v.status, "Rider");
    assert_eq!(
        v.items,
        [
            "First ride",
            "Where to ride",
            "Open rooms",
            "Planned rides",
            "Workshop",
            "Trainer & sensors",
            "More"
        ]
    );
    let list = v.list.expect("the room's list");
    assert!(
        list.iter()
            .all(|r| r.icon.is_some() && !r.second.is_empty())
    );
    // Nothing of a ride's HUD in the room.
    let r = app.world().resource::<RideView>();
    assert_eq!(r.status, "", "the HUD's status line in the room");
    no_ride(&app);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Any key, button, click or tap ends the flight, and does nothing else.
#[test]
fn every_device_skips_the_flight() {
    type Press = fn(&mut App, Entity);
    let devices: [(&str, Press); 5] = [
        ("a key", |a, _| {
            a.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(KeyCode::Space);
        }),
        ("Esc", |a, _| {
            a.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(KeyCode::Escape);
        }),
        ("a gamepad", |a, pad| {
            a.world_mut()
                .get_mut::<Gamepad>(pad)
                .unwrap()
                .digital_mut()
                .press(GamepadButton::South);
        }),
        ("a click", |a, _| {
            a.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .press(MouseButton::Left);
        }),
        ("a tap", |a, w| {
            a.world_mut().write_message(TouchInput {
                phase: TouchPhase::Started,
                position: Vec2::new(300.0, 200.0),
                window: w,
                force: None,
                id: 1,
            });
        }),
    ];
    for (what, press) in devices {
        let dir = temp("list-skip");
        let mut app = app_with(&dir, &["--start-room"]);
        let pad = app.world_mut().spawn(Gamepad::default()).id();
        frames(&mut app, 20);
        assert!(camera(&app).1, "{what}: the flight is under way");
        press(&mut app, pad);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset_all();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .reset_all();
        app.world_mut()
            .get_mut::<Gamepad>(pad)
            .unwrap()
            .digital_mut()
            .reset_all();
        assert!(!camera(&app).1, "{what} does not end the flight");
        frames(&mut app, 3);
        assert_eq!(page(&app), Some(Page::Room), "{what}");
        assert_eq!(camera(&app).0, Some(View::Home), "{what}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Every row of the list by keys, gamepad and touch: its page, and Back to
/// the list with the same row focused; Esc, B and the back gesture on the
/// list open *More*, and once more leave it.
#[test]
fn every_row_works_on_every_device() {
    for via in [Via::Keys, Via::Pad, Via::Touch] {
        let dir = temp(&format!("list-rows-{via:?}"));
        let mut app = app_with(&dir, &["--start-room"]);
        to_the_list(&mut app);
        let mut hand = Driver::new(&mut app, via);
        for (row, leads) in [
            ("Where to ride", Page::Sub(Sub::Worlds)),
            ("Open rooms", Page::OpenRooms),
            ("Planned rides", Page::Planned),
            ("Trainer & sensors", Page::Sub(Sub::Devices)),
            ("More", Page::RoomMore),
        ] {
            assert!(hand.pick(&mut app, row), "{via:?}: {row}");
            app.update();
            assert_eq!(page(&app), Some(leads), "{via:?}: {row}");
            hand.back(&mut app);
            app.update();
            assert_eq!(page(&app), Some(Page::Room), "{via:?}: back from {row}");
            let v = view(&app);
            assert_eq!(v.items[v.focused], row, "{via:?}");
        }
        // The workshop: the camera turns to the bikes, the list goes; Back
        // brings both.
        assert!(hand.pick(&mut app, "Workshop"));
        frames(&mut app, 80);
        assert_eq!(page(&app), None, "{via:?}");
        assert_eq!(camera(&app).0, Some(View::Overview), "{via:?}");
        run(&mut app, &["workshop back"]);
        frames(&mut app, 80);
        assert_eq!(page(&app), Some(Page::Room), "{via:?}: back in the list");
        assert_eq!(camera(&app).0, Some(View::Home), "{via:?}");
        hand.back(&mut app);
        assert_eq!(
            page(&app),
            Some(Page::RoomMore),
            "{via:?}: Back on the list"
        );
        hand.back(&mut app);
        assert_eq!(page(&app), Some(Page::Room), "{via:?}");
        no_ride(&app);
        // The first ride: one press.
        assert!(hand.pick(&mut app, "First ride"));
        until(&mut app, "the first ride", riding);
        assert_eq!(page(&app), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A simulated trainer that is remembered: it connects when the test says.
fn trainer(dir: &Path) -> (App, Arc<Mutex<Vec<Sender<DeviceEvent>>>>) {
    let file = dir.join("devices.toml");
    std::fs::write(
        &file,
        "[[device]]\nid = \"hci0/dev_00_00_00_00_00_01\"\nname = \"Made-up Trainer\"\nkind = \"trainer\"\n",
    )
    .unwrap();
    let sent: Arc<Mutex<Vec<Sender<DeviceEvent>>>> = Arc::default();
    let io = sent.clone();
    let start = ["--start-room", "--devices-file", file.to_str().unwrap()];
    let app = app_built(dir, &start, |a| {
        a.insert_resource(DeviceIo {
            connect: Box::new(move |_, name| {
                let (ev_tx, events) = channel();
                let (commands, cmd_rx) = channel();
                io.lock().unwrap().push(ev_tx);
                // The commands are read by nobody.
                std::mem::forget(cmd_rx);
                Ok(DeviceHandle {
                    name: name.into(),
                    events,
                    commands,
                })
            }),
            scan: Arc::new(|_, _, _| Ok(())),
            ant: None,
        });
    });
    (app, sent)
}

/// Without a trainer the list begins with *Connect your trainer*, marked,
/// and a ride asks once: *Ride with the test rider* rides, and no ride of
/// this start asks again.
#[test]
fn a_ride_without_a_trainer_asks_once() {
    for via in [Via::Keys, Via::Pad, Via::Touch] {
        let dir = temp(&format!("list-ask-{via:?}"));
        let file = dir.join("none.toml");
        let start = ["--start-room", "--devices-file", file.to_str().unwrap()];
        let mut app = app_built(&dir, &start, |a| {
            a.insert_resource(DeviceIo {
                connect: Box::new(|_, _| panic!("nothing to connect to")),
                scan: Arc::new(|_, _, _| Ok(())),
                ant: None,
            });
        });
        to_the_list(&mut app);
        let v = view(&app);
        assert_eq!(v.items[0], "Connect your trainer");
        assert_eq!(v.items.len(), 7, "{:?}", v.items);
        assert!(v.list.unwrap()[0].mark);
        let mut hand = Driver::new(&mut app, via);
        assert!(hand.pick(&mut app, "First ride"));
        app.update();
        assert_eq!(page(&app), Some(Page::NoTrainer), "{via:?}");
        assert_eq!(
            view(&app).text,
            ["No trainer is chosen. Without one the test rider pedals for you."]
        );
        no_ride(&app);
        // Back: nothing rides.
        hand.back(&mut app);
        assert_eq!(page(&app), Some(Page::Room));
        assert!(hand.pick(&mut app, "First ride"));
        assert!(hand.pick(&mut app, "Ride with the test rider"));
        until(&mut app, "the ride", riding);
        until(&mut app, "the test rider pedals", |w| {
            w.resource::<ClientState>().0.device_power_w() > 50.0
        });
        run(&mut app, &["ride.end"]);
        to_the_list(&mut app);
        // Asked once per start; now there is a ride to repeat.
        assert!(hand.pick(&mut app, "Ride again"), "{:?}", view(&app).items);
        until(&mut app, "the ride again", riding);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A trainer that is still connecting: the ride waits under its cover, and
/// goes on when it is there – or without it.
#[test]
fn a_ride_waits_for_the_trainer_that_connects() {
    for comes in [true, false] {
        let dir = temp(&format!("list-wait-{comes}"));
        let (mut app, sent) = trainer(&dir);
        app.add_plugins(ocw_ui::start_cover::StartCoverPlugin);
        to_the_list(&mut app);
        assert_eq!(
            ocw_ui::room::trainer(app.world()),
            TrainerNow::Connecting("Made-up Trainer".into())
        );
        let list = view(&app).list.unwrap();
        assert!(list.iter().all(|r| !r.mark), "nothing to choose");
        run(&mut app, &["ride.switch --route hills"]);
        until(&mut app, "the ride's client", riding);
        frames(&mut app, 300);
        let covered = |a: &App| a.world().resource::<StartCover>().covered();
        assert!(covered(&app), "the ride waits");
        assert_eq!(page(&app), Some(Page::WaitTrainer));
        assert!(view(&app).over_cover, "the question is under the cover");
        if comes {
            sent.lock().unwrap()[0]
                .send(DeviceEvent::Connected {
                    kind: "Made-up Trainer",
                })
                .unwrap();
        } else {
            let mut hand = Driver::new(&mut app, Via::Keys);
            assert!(hand.pick(&mut app, "Ride without it"));
        }
        until(&mut app, "the ride", |w| {
            !w.resource::<StartCover>().covered()
        });
        assert_eq!(page(&app), None);
        let waiting = app.world().resource::<RoomPages>().waiting.clone();
        assert_eq!(waiting, None);
        let power = |w: &World| w.resource::<ClientState>().0.device_power_w();
        if comes {
            frames(&mut app, 50);
            assert_eq!(power(app.world()), 0.0, "the test rider rides too");
        } else {
            until(&mut app, "the test rider", |w| power(w) > 50.0);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// *Ride again* repeats the last ride's start point and workout, says what
/// it repeats, and is there after the app was started anew.
#[test]
fn ride_again_repeats_the_last_ride() {
    let dir = temp("list-again");
    let world = dir.join("streamtown.ocwpkg");
    std::fs::write(&world, crate::world_stream::tests::package().to_bytes()).unwrap();
    let line = format!(
        "ride.switch --world {} --free-ride --start 4000,500",
        world.display()
    );
    let files = crate::config::ConfigFiles::in_dir(&dir.join("config"));
    let start = ["--start-room", "--virtual"];
    let app_of = || {
        let f = files.clone();
        let mut app = app_built(&dir, &start, |a| {
            a.insert_resource(f);
        });
        to_the_list(&mut app);
        app
    };
    let again = |app: &App| {
        let v = view(app);
        let i = v.items.iter().position(|l| l == "Ride again")?;
        Some(v.list?[i].second.clone())
    };
    let mut app = app_of();
    assert_eq!(again(&app), None);
    run(&mut app, &[&line]);
    until(&mut app, "the ride", riding);
    run(
        &mut app,
        &["workout start --example short-demo", "ride.end"],
    );
    to_the_list(&mut app);
    let says = again(&app).expect("the row");
    assert!(says.contains("short-demo"), "{says}");
    drop(app);
    let mut app = app_of();
    assert_eq!(again(&app).as_deref(), Some(says.as_str()));
    let mut hand = Driver::new(&mut app, Via::Keys);
    assert!(hand.pick(&mut app, "Ride again"));
    until(&mut app, "the ride again", riding);
    let ride = app.world().resource::<crate::ride::CurrentRide>();
    let now = ride.choice.to_line().replace('"', "");
    assert_eq!(now, line);
    until(&mut app, "its workout", |w| {
        w.resource::<crate::workout::Workouts>().0.run().is_some()
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// *Ride again* in a room that is closed: why, and the choice of the same
/// place alone or the rooms.
#[test]
fn ride_again_in_a_closed_room_offers_the_place_alone() {
    let dir = temp("list-closed");
    let files = crate::config::ConfigFiles::in_dir(&dir.join("config"));
    let last = crate::ride::again::LastRide {
        again: "room.join tuesday 47.141 9.521".into(),
        place: "Vaduz".into(),
        with: "Tuesday ride".into(),
        alone: Some("ride.switch --route hills".into()),
        workout: None,
    };
    crate::config::save_last_ride(&files, &last).unwrap();
    let mut app = app_built(&dir, &["--start-room", "--virtual"], |a| {
        a.insert_resource(files);
    });
    app.insert_resource(crate::ride::public::PublicFetcher(Arc::new(|url| {
        assert!(url.contains("room=tuesday"), "{url}");
        Err(format!("join info {url} not fetched: http status: 404"))
    })));
    to_the_list(&mut app);
    let mut hand = Driver::new(&mut app, Via::Pad);
    assert!(hand.pick(&mut app, "Ride again"));
    until(&mut app, "the page", |w| {
        w.resource::<MenuState>().menu.page() == Some(Page::NotStarted)
    });
    let v = view(&app);
    let why = v.text.join(" ");
    assert!(why.contains("not open any more"), "{why}");
    assert_eq!(v.items, ["The same place alone", "Open rooms", "Close"]);
    assert!(hand.pick(&mut app, "The same place alone"));
    until(&mut app, "the ride alone", riding);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The bike ridden out of the room wears the paint the room shows: the
/// first rides began on a dark frame while the room's bike was blue.
#[test]
fn the_ridden_bike_has_the_paint_of_the_one_in_the_room() {
    let dir = temp("list-paint");
    let mut app = app_with(&dir, &["--start-room"]);
    to_the_list(&mut app);
    let stand = {
        let s = app.world().resource::<WorkshopState>();
        let bike = s.wallet.get("Rider").expect("a garage").active_bike();
        (bike.profile(), bike.paint())
    };
    run(&mut app, &["ride.switch --route loop"]);
    until(&mut app, "the ride", |w| {
        riding(w) && !w.resource::<RideView>().riders.is_empty()
    });
    let me = app.world().resource::<RideView>();
    let me = me.riders.first().expect("the rider");
    assert_eq!(
        me.look.expect("a look").frame,
        stand.1.expect("a paint"),
        "{stand:?}"
    );
    // Painted in the workshop: the next ride has it too.
    run(&mut app, &["ride.end"]);
    to_the_list(&mut app);
    run(&mut app, &["workshop.paint #C2185B"]);
    frames(&mut app, 3);
    run(&mut app, &["ride.switch --route loop"]);
    until(&mut app, "the second ride", |w| {
        riding(w) && !w.resource::<RideView>().riders.is_empty()
    });
    let v = app.world().resource::<RideView>();
    let me = v.riders.first().expect("the rider");
    assert_eq!(me.look.expect("a look").frame, ocw_core::Rgb(0xC2185B));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The ride's cover is over the room before the frame that builds the ride:
/// that frame takes seconds with a large world, and the room stood still.
#[test]
fn the_cover_comes_before_the_ride_is_built() {
    let dir = temp("list-cover");
    let mut app = app_with(&dir, &["--start-room"]);
    app.add_plugins(ocw_ui::start_cover::StartCoverPlugin);
    to_the_list(&mut app);
    app.world_mut()
        .resource_mut::<ConsoleState>()
        .queue("ride.switch --route hills");
    let mut covered = 0;
    let t = Instant::now();
    while ocw_ui::room::in_room(app.world()) {
        assert!(t.elapsed() < Duration::from_secs(60));
        app.update();
        let there = app
            .world()
            .get_resource::<StartCover>()
            .is_some_and(StartCover::covered);
        if there && ocw_ui::room::in_room(app.world()) {
            covered += 1;
        }
    }
    assert!(
        covered >= 2,
        "{covered} frames of the cover before the ride"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The mark and the rows by name: a guard for the shared model.
#[test]
fn the_list_has_a_picture_for_every_row() {
    use std::collections::HashSet;
    let rows = [
        RoomRow::Again,
        RoomRow::Where,
        RoomRow::Rooms,
        RoomRow::Planned,
        RoomRow::Workshop,
        RoomRow::Trainer,
        RoomRow::More,
    ];
    let pictures: HashSet<_> = rows.iter().map(|r| r.icon()).collect();
    assert_eq!(pictures.len(), rows.len());
}
