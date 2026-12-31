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
use ocw_render::workshop::WorkshopView;
use ocw_ui::menu::MenuState;
use ocw_ui::menu_walk::{Driver, Via};
use ocw_ui::room::RoomPages;
use ocw_ui::start_cover::StartCover;
use ocw_ui::workshop::WorkshopState;
use ocw_ui::workshop::camera::{START_FLIGHT_S, Shot, View};

use crate::connection::ClientState;
use crate::devices::DeviceIo;
use crate::room_tests::{no_ride, run};
use crate::there_and_back_tests::in_sight;
use crate::walk_tests::{app_built, app_with, temp};

/// Updates until the flight at the start is over and the list is open and
/// takes Enter (0.3 s later).
pub(crate) fn to_the_list(app: &mut App) {
    for _ in 0..400 {
        if page(app) == Some(Page::Room) {
            frames(app, 16);
            return;
        }
        app.update();
    }
    panic!("no list in the room: {:?}", page(app));
}

pub(crate) fn page(app: &App) -> Option<Page> {
    app.world().resource::<MenuState>().menu.page()
}

pub(crate) fn view(app: &App) -> MenuView {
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

pub(crate) fn frames(app: &mut App, n: usize) {
    for _ in 0..n {
        app.update();
    }
}

/// How long a test waits for something at most: 60 s for what a thread does,
/// and 5000 frames (100 s of the app's time) for what the app does. Both have
/// to be over: a slow machine draws few frames in a minute, a fast one many.
/// What only the app's time brings waits with `planned_wait_tests::hears`.
pub(crate) struct Patience {
    since: Instant,
    frames: u32,
}

impl Patience {
    pub(crate) fn new() -> Self {
        Self {
            since: Instant::now(),
            frames: 0,
        }
    }

    /// Whether one more frame is waited for.
    pub(crate) fn one_more(&mut self) -> bool {
        self.frames += 1;
        self.frames <= 5000 || self.since.elapsed() < Duration::from_secs(60)
    }
}

pub(crate) fn until(app: &mut App, what: &str, done: impl Fn(&World) -> bool) {
    let mut patience = Patience::new();
    while patience.one_more() {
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
        "not within 60 s and 5000 frames: {what}\npage {:?}\n{}, {power:?} W\n{log}",
        page(app),
        v.status
    );
}

pub(crate) fn riding(w: &World) -> bool {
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
    // The wall has its light.
    assert!(app.world().resource::<WorkshopView>().wall_lights);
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
    fn key(a: &mut App, k: KeyCode) {
        a.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(k);
    }
    let devices: [(&str, Press); 9] = [
        ("a key", |a, _| key(a, KeyCode::Space)),
        ("Esc", |a, _| key(a, KeyCode::Escape)),
        ("Enter", |a, _| key(a, KeyCode::Enter)),
        ("an arrow", |a, _| key(a, KeyCode::ArrowRight)),
        ("Tab", |a, _| key(a, KeyCode::Tab)),
        ("V", |a, _| key(a, KeyCode::KeyV)),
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
        assert_eq!(view(&app).focused, 0, "{what}: a row");
        no_ride(&app);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// An Enter or a click meant to skip the flight that comes just after it
/// does not start the list's first row; 0.3 s later it does.
#[test]
fn a_late_skip_does_not_start_a_ride() {
    let press = |app: &mut App, click: bool| {
        if click {
            let e = ocw_render::menu::MenuPointerEvent::Click(0);
            app.world_mut()
                .resource_mut::<ocw_render::menu::MenuPointer>()
                .0
                .push(e);
        } else {
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(KeyCode::Enter);
        }
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset_all();
        frames(app, 2);
    };
    for click in [false, true] {
        let dir = temp(&format!("list-late-{click}"));
        let mut app = app_with(&dir, &["--start-room"]);
        app.add_plugins(ocw_ui::start_cover::StartCoverPlugin);
        while page(&app).is_none() {
            app.update();
        }
        press(&mut app, click);
        assert_eq!(page(&app), Some(Page::Room), "click {click}");
        no_ride(&app);
        frames(&mut app, 16);
        press(&mut app, click);
        until(&mut app, "the first ride", in_sight);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// *Reduced motion* in the settings: no flight, whatever has run of the
/// settings' console lines when the room opens (the first frame).
#[test]
fn reduced_motion_opens_at_the_list() {
    let dir = temp("list-motion");
    let mut app = app_built(&dir, &["--start-room", "--virtual"], |a| {
        let mut s = ocw_ui::settings::UserSettings::default();
        s.settings.set("display.reduced_motion", "on").unwrap();
        a.insert_resource(s);
    });
    for n in 0..10 {
        assert!(!camera(&app).1, "the flight, frame {n}");
        app.update();
    }
    assert_eq!(page(&app), Some(Page::Room));
    assert_eq!(camera(&app).0, Some(View::Home));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The flight waits under the start cover, and frames of 0.2 s make it
/// slower, not jump.
#[test]
fn the_flight_waits_for_the_cover_and_never_jumps() {
    use bevy::time::TimeUpdateStrategy::ManualDuration;
    use ocw_ui::start_cover::CoverFor;
    let dir = temp("list-steady");
    let mut app = app_with(&dir, &["--start-room"]);
    app.insert_resource(StartCover::new(CoverFor::Workshop));
    app.insert_resource(ManualDuration(Duration::from_millis(200)));
    let eye = |a: &App| a.world().resource::<WorkshopView>().eye;
    // (The frame that opens the room is before the first hold.)
    frames(&mut app, 3);
    let at = eye(&app);
    frames(&mut app, 100);
    assert!(
        camera(&app).1 && eye(&app) == at,
        "it flies under the cover"
    );
    app.world_mut().remove_resource::<StartCover>();
    let (mut n, mut last) = (0, at);
    while camera(&app).1 {
        app.update();
        let now = eye(&app);
        assert!(now.distance(last) < 0.3, "a jump: {last} -> {now}");
        (n, last) = (n + 1, now);
        assert!(n < 1000);
    }
    assert!(n as f32 >= START_FLIGHT_S / 0.05 - 5.0, "{n} frames");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The workshop's panel stands at the bike's list.
fn at_the_panel(app: &App) -> bool {
    let p = app.world().resource::<WorkshopView>().page.clone();
    p.is_some_and(|p| p.title.is_none() && p.tabs.1 == 0)
}

/// The workshop by the mouse: it opens at its panel, and right click and the
/// panel's ‹ Back button both lead to the list.
#[test]
fn the_mouse_finds_the_way_back_from_the_workshop() {
    use bevy::window::PrimaryWindow;
    use ocw_render::menu::{MenuPointer, MenuPointerEvent};
    use ocw_render::workshop::{WorkshopPointer, WorkshopPointerEvent};
    use ocw_render::workshop_page::Target;
    let dir = temp("list-mouse");
    let mut app = app_with(&dir, &["--start-room"]);
    let mut window = Window::default();
    window.set_cursor_position(Some(Vec2::new(640.0, 200.0)));
    app.world_mut().spawn((window, PrimaryWindow));
    to_the_list(&mut app);
    let button = |app: &mut App, b: MouseButton| {
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(b);
        app.update();
        let mut m = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
        m.clear();
        m.release(b);
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
    };
    for by_button in [false, true] {
        let i = view(&app).items.iter().position(|r| r == "Workshop");
        button(&mut app, MouseButton::Left);
        app.world_mut()
            .resource_mut::<MenuPointer>()
            .0
            .push(MenuPointerEvent::Click(i.expect("the row")));
        frames(&mut app, 80);
        assert_eq!(camera(&app).0, Some(View::List(Shot::Bike)));
        assert!(at_the_panel(&app));
        if by_button {
            app.world_mut()
                .resource_mut::<WorkshopPointer>()
                .0
                .push(WorkshopPointerEvent::Page(Target::Back));
        } else {
            button(&mut app, MouseButton::Right);
        }
        frames(&mut app, 80);
        assert_eq!(page(&app), Some(Page::Room), "button {by_button}");
        assert_eq!(camera(&app).0, Some(View::Home));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every row of the list by keys, gamepad and touch: its page, and Back to
/// the list with the same row focused; Esc, B and the back gesture on the
/// list open *More*, and once more leave it.
#[test]
fn every_row_works_on_every_device() {
    for via in [Via::Keys, Via::Pad, Via::Touch] {
        let dir = temp(&format!("list-rows-{via:?}"));
        let mut app = app_with(&dir, &["--start-room"]);
        app.add_plugins(ocw_ui::start_cover::StartCoverPlugin);
        to_the_list(&mut app);
        let mut hand = Driver::new(&mut app, via);
        for (row, leads) in [
            ("Where to ride", Page::Sub(Sub::Worlds)),
            ("Open rooms", Page::Sub(Sub::OpenRooms)),
            ("Planned rides", Page::Sub(Sub::PlannedRides)),
            ("Trainer & sensors", Page::Sub(Sub::Devices)),
            ("More", Page::RoomMore),
        ] {
            assert!(hand.pick(&mut app, row), "{via:?}: {row}");
            app.update();
            assert_eq!(page(&app), Some(leads), "{via:?}: {row}");
            if row == "Where to ride" {
                // Nothing there speaks of a ride.
                let v = view(&app);
                let rides = |r: &String| r == "Near me" || r == "About this place";
                assert!(!v.items.iter().any(rides), "{:?}", v.items);
                assert!(!v.text.join(" ").contains("saved"), "{:?}", v.text);
            }
            hand.back(&mut app);
            app.update();
            assert_eq!(page(&app), Some(Page::Room), "{via:?}: back from {row}");
            let v = view(&app);
            assert_eq!(v.items[v.focused], row, "{via:?}");
        }
        // The workshop: the camera turns to the bike, the workshop's panel
        // comes for the list; the device's way back brings both back.
        if via == Via::Touch {
            for phase in [TouchPhase::Started, TouchPhase::Ended] {
                app.world_mut().write_message(TouchInput {
                    phase,
                    position: Vec2::new(300.0, 200.0),
                    window: Entity::PLACEHOLDER,
                    force: None,
                    id: 1,
                });
                app.update();
            }
        }
        assert!(hand.pick(&mut app, "Workshop"));
        frames(&mut app, 80);
        assert_eq!(page(&app), None, "{via:?}");
        assert_eq!(camera(&app).0, Some(View::List(Shot::Bike)), "{via:?}");
        assert!(at_the_panel(&app), "{via:?}");
        match via {
            Via::Keys => {
                app.world_mut()
                    .resource_mut::<ButtonInput<KeyCode>>()
                    .press(KeyCode::Escape);
                app.update();
                app.world_mut()
                    .resource_mut::<ButtonInput<KeyCode>>()
                    .reset_all();
            }
            Via::Touch => {
                app.world_mut()
                    .resource_mut::<ocw_render::workshop::WorkshopPointer>()
                    .0
                    .push(ocw_render::workshop::WorkshopPointerEvent::Page(
                        ocw_render::workshop_page::Target::Back,
                    ));
            }
            _ => hand.back(&mut app),
        }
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
        until(&mut app, "the first ride", in_sight);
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

/// A *Ride again* that was cancelled, or whose load failed, leaves nothing:
/// the same place chosen by hand has no workout nobody asked for.
#[test]
fn a_cancelled_ride_again_leaves_no_workout() {
    use std::sync::atomic::Ordering;
    let ride = "ride.switch --route hills";
    for cancelled in [true, false] {
        let dir = temp(&format!("list-again-off-{cancelled}"));
        let files = crate::config::ConfigFiles::in_dir(&dir.join("config"));
        let last = crate::ride::again::LastRide {
            again: ride.into(),
            place: "hills".into(),
            workout: Some("workout start --example short-demo".into()),
            ..Default::default()
        };
        crate::config::save_last_ride(&files, &last).unwrap();
        let mut app = app_built(&dir, &["--start-room", "--virtual"], |a| {
            a.insert_resource(files);
        });
        let (loads, go) = crate::there_and_back_tests::slow(&mut app);
        to_the_list(&mut app);
        run(&mut app, &["ride.again"]);
        // (The load starts on its own thread.)
        until(&mut app, "the load", |_| {
            loads.started.load(Ordering::SeqCst) == 1
        });
        if cancelled {
            run(&mut app, &["ride.cancel"]);
        }
        go.send(Err("the map is broken".into())).unwrap();
        if !cancelled {
            until(&mut app, "the reason", |w| {
                w.resource::<MenuState>().menu.page() == Some(Page::NotStarted)
            });
        }
        // The first load has taken the error: the next one is not sent it.
        until(&mut app, "the load's end", |w| {
            w.resource::<crate::ride::progress::Gate>().running() == 0
        });
        frames(&mut app, 5);
        no_ride(&app);
        go.send(Ok(())).unwrap();
        run(&mut app, &[ride]);
        until(&mut app, "the ride by hand", riding);
        frames(&mut app, 30);
        let running = app.world().resource::<crate::workout::Workouts>().0.run();
        assert!(running.is_none(), "cancelled {cancelled}: a workout runs");
        let _ = std::fs::remove_dir_all(&dir);
    }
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

/// The start room's workshop, *Rider* tab, *Name, height, weight*: the
/// rider's own page; a new name keeps the panel, the garage and the hearts,
/// Back is the *Rider* tab and only the next one the list.
#[test]
fn the_riders_own_page_leads_back_to_the_rider_tab_in_the_room() {
    use ocw_render::workshop::{WorkshopPointer, WorkshopPointerEvent};
    use ocw_render::workshop_page::Target;
    let dir = temp("list-own-rider");
    let mut app = app_with(&dir, &["--start-room"]);
    to_the_list(&mut app);
    run(&mut app, &["workshop open"]);
    frames(&mut app, 80);
    let press = |app: &mut App, t: Target| {
        let mut p = app.world_mut().resource_mut::<WorkshopPointer>();
        p.0.push(WorkshopPointerEvent::Page(t));
        frames(app, 80);
    };
    press(&mut app, Target::Tab(2));
    let panel = |app: &App| {
        let p = app.world().resource::<WorkshopView>().page.clone();
        p.map(|p| (p.tabs.1, p.title.clone()))
    };
    assert_eq!(panel(&app), Some((2, None)));
    let own = {
        let v = app.world().resource::<WorkshopView>();
        let rows = &v.page.as_ref().unwrap().list;
        rows.iter().position(|r| r.name == "Name, height, weight")
    };
    press(&mut app, Target::Row(own.expect("the row")));
    assert_eq!(page(&app), Some(Page::Sub(Sub::OwnRider)));
    let at = camera(&app).0;
    assert!(at.is_some_and(|v| !v.at_wall()), "the camera stays: {at:?}");
    let before = ocw_ui::profiles::local_rider(app.world()).name;
    let mut hand = Driver::new(&mut app, Via::Keys);
    assert!(hand.pick(&mut app, "Name"));
    frames(&mut app, 80);
    let after = ocw_ui::profiles::local_rider(app.world()).name;
    assert_ne!(after, before);
    assert_eq!(page(&app), Some(Page::Sub(Sub::OwnRider)), "still open");
    {
        let s = app.world().resource::<WorkshopState>();
        let hearts = i64::from(ocw_core::hearts::START_HEARTS);
        assert_eq!(s.wallet.balance(&after), hearts);
        assert!(s.wallet.get(&before).is_none(), "the garage moved along");
    }
    run(&mut app, &["menu back"]);
    frames(&mut app, 80);
    assert_eq!(page(&app), None);
    assert_eq!(panel(&app), Some((2, None)), "the Rider tab again");
    press(&mut app, Target::Back);
    assert_eq!(page(&app), Some(Page::Room));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `workshop.dress try-on` from the list shows the rider on the bike (its
/// last step was lost at the wall).
#[test]
fn try_on_from_the_list_shows_the_rider_on_the_bike() {
    let dir = temp("list-try-on");
    let mut app = app_with(&dir, &["--start-room"]);
    to_the_list(&mut app);
    run(&mut app, &["workshop.dress try-on"]);
    frames(&mut app, 80);
    assert_eq!(camera(&app).0, Some(View::TryOn));
    let _ = std::fs::remove_dir_all(&dir);
}
