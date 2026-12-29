//! Between the start room and a ride (spec 3.2.8 stage 2), as the rider
//! does it: the loading strip and *Cancel*, a ride that does not start, *End
//! ride*, a hosted ride, the end card, two rides in a row, the kiosk.
//! Headless, with the desktop's plugins ([`crate::walk_tests`]).

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bevy::prelude::*;
use ocw_client::menu::model::{Action, Page};
use ocw_render::console::{ConsoleState, Permission};
use ocw_render::menu::MenuView;
use ocw_render::package::PackageWorld;
use ocw_ui::menu::MenuState;
use ocw_ui::menu_walk::{Driver, Via};
use ocw_ui::room::{RoomAccess, RoomPages};
use ocw_ui::workshop::WorkshopState;

use crate::Args;
use crate::connection::ClientState;
use crate::recording::Recording;
use crate::ride::progress::Gate;
use crate::ride::{CurrentRide, LoaderFor};
use crate::room_tests::{files, loudest, no_ride, run};
use crate::walk_tests::{app_with, temp};

/// The desktop in the start room, recording every ride; its rides run on
/// the local server's own thread, as in the app (not stepped).
pub(crate) fn room(dir: &Path) -> App {
    let mut app = app_with(dir, &["--start-room", "--record", "true"]);
    as_in_the_app(&mut app, dir);
    app
}

/// Whether the app was told to end.
#[derive(Resource, Default)]
struct Quit(bool);

/// The world and the client at the head of the frame.
#[derive(Resource, Default)]
struct Had(bool, bool);

/// What the walks' app leaves out: the server's own thread, the start
/// cover, an activities folder of this test alone.
fn as_in_the_app(app: &mut App, dir: &Path) {
    app.world_mut().resource_mut::<Args>().capture = None;
    app.add_plugins(ocw_ui::start_cover::StartCoverPlugin)
        .insert_resource(crate::activities::ActivitiesFolder {
            dir: dir.join("activities"),
            label: "OCW/Activities".into(),
        })
        .init_resource::<Quit>()
        .init_resource::<Had>()
        // Nothing of a ride goes away while a frame is worked on: the
        // drawing systems (not in these tests) look once whether there is a
        // world and then use it. *Back to the room* ended the app so.
        .add_systems(
            First,
            (|c: Option<Res<ClientState>>, mut h: ResMut<Had>| h.1 = c.is_some())
                .after(crate::ride::room::go_to_room),
        )
        .add_systems(
            RunFixedMainLoop,
            (|w: Option<Res<PackageWorld>>, mut h: ResMut<Had>| h.0 = w.is_some())
                .in_set(RunFixedMainLoopSystems::BeforeFixedMainLoop),
        )
        .add_systems(
            PostUpdate,
            |w: Option<Res<PackageWorld>>, c: Option<Res<ClientState>>, h: Res<Had>| {
                assert!(w.is_some() || !h.0, "the world went away in a frame");
                assert!(c.is_some() || !h.1, "the client went away in a frame");
            },
        )
        .add_systems(
            Last,
            |mut m: MessageReader<AppExit>, mut q: ResMut<Quit>| {
                q.0 |= m.read().count() > 0;
            },
        );
    run(
        app,
        &[
            "set activities.min_duration 0",
            "set activities.min_distance 0",
            "sim.power 150",
        ],
    );
}

/// A frame of the app, and its 20 ms of sound played (an output that plays
/// nothing would fill the mixer's queue).
fn frame(app: &mut App) {
    app.update();
    loudest(app, 0.02);
}

/// How long a test waits for something at most (a busy machine is slow).
const AT_MOST: Duration = Duration::from_secs(60);

pub(crate) fn until(app: &mut App, what: &str, done: impl Fn(&World) -> bool) {
    let mut patience = crate::room_list_tests::Patience::new();
    while patience.one_more() {
        frame(app);
        if done(app.world()) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let w = app.world();
    let cover = w.get_resource::<ocw_ui::start_cover::StartCover>();
    panic!(
        "not within 60 s and 5000 frames: {what}\n{}\npage {:?}, covered {:?}, access {:?}, workshop {}, to go {:?} m",
        log(app),
        page(app),
        cover.map(|c| c.covered()),
        w.resource::<RoomAccess>(),
        w.resource::<WorkshopState>().scene.is_some(),
        w.get_resource::<ClientState>()
            .and_then(|c| c.0.route_to_go_m()),
    );
}

pub(crate) fn log(app: &App) -> String {
    app.world().resource::<ConsoleState>().log().join("\n")
}

pub(crate) fn frames(app: &mut App, n: usize) {
    for _ in 0..n {
        frame(app);
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// In a ride, and the rider sees it (the strip is gone too).
pub(crate) fn in_sight(w: &World) -> bool {
    let cover = w.get_resource::<ocw_ui::start_cover::StartCover>();
    riding(w)
        && cover.is_none_or(|c| !c.covered())
        && w.resource::<MenuState>().menu.page() != Some(Page::LoadingRide)
}

pub(crate) fn riding(w: &World) -> bool {
    !ocw_ui::room::in_room(w)
        && w.get_resource::<ClientState>()
            .is_some_and(|c| c.0.rider_id().is_some())
}

/// `line` out of the room until the rider is on the road and `s` seconds of
/// the ride are recorded.
fn ride_for(app: &mut App, line: &str, s: f64) {
    run(app, &[line]);
    until(app, "a ride with a recording", |w| {
        riding(w) && w.resource::<Recording>().recorder.duration_s() >= s
    });
}

/// The second of [`clock_stands`] (2026-12-09 10:05:00 UTC).
const SECOND: i64 = 1_796_810_700;

/// Every ride from now on begins in the same second of the clock. It can be
/// set back between two rides, and here game time runs faster than it: two
/// rides of a test began in one second now and then. (The first record is
/// made here; the app's own recording waits for it.)
fn clock_stands(app: &mut App) {
    let first = |time: Res<Time>, client: Res<ClientState>, mut rec: ResMut<Recording>| {
        if rec.recorder.records().is_empty() {
            let t = time.elapsed_secs_f64();
            ocw_client::recording::observe_client(&mut rec.recorder, &client.0, t, SECOND);
            rec.enabled = !rec.recorder.records().is_empty();
        }
    };
    app.add_systems(
        Update,
        first
            .before(crate::recording::record)
            .run_if(ocw_ui::room::in_ride),
    );
}

fn began(app: &App) -> Option<i64> {
    app.world().resource::<Recording>().recorder.start_unix_s()
}

pub(crate) fn page(app: &App) -> Option<Page> {
    app.world().resource::<MenuState>().menu.page()
}

fn view(app: &App) -> MenuView {
    app.world().resource::<MenuView>().clone()
}

/// The finished rides on disk and the unfinished ones.
fn rides(dir: &Path) -> (usize, usize) {
    let f = files(dir);
    let n = |end: &str| f.iter().filter(|x| x.ends_with(end)).count();
    (n(".fit"), n(".fit.part"))
}

/// Loads that wait to be let go, one after the other.
pub(crate) struct Slow {
    go: Mutex<Receiver<Result<(), String>>>,
    pub(crate) started: AtomicUsize,
}

/// The app's loads wait until the test sends what becomes of them.
pub(crate) fn slow(app: &mut App) -> (Arc<Slow>, Sender<Result<(), String>>) {
    let (tx, rx) = channel();
    let s = Arc::new(Slow {
        go: Mutex::new(rx),
        started: AtomicUsize::new(0),
    });
    let l = s.clone();
    app.insert_resource(LoaderFor(Arc::new(move |args: &Args| {
        l.started.fetch_add(1, Ordering::SeqCst);
        crate::ride::progress::tiles(31, 50);
        let go = l.go.lock().unwrap().recv();
        go.unwrap_or_else(|_| Err("the test is over".into()))?;
        crate::ride::setup::build(args)
    })));
    (s, tx)
}

/// Two rides with the room between them: each has its own recording, and
/// after each nothing of it is left – no client, no world, no server
/// thread, no sound, no entity more than before.
#[test]
fn two_rides_in_a_row_leave_nothing_behind() {
    let dir = temp("back-two");
    let mut app = room(&dir);
    let world = dir.join("streamtown.ocwpkg");
    std::fs::write(&world, crate::world_stream::tests::package().to_bytes()).unwrap();
    let line = format!(
        "ride.switch --world {} --free-ride --start 4000,500",
        world.display()
    );
    let mut entities = Vec::new();
    for n in 1..=2usize {
        // The room's power is not the last ride's.
        run(&mut app, &[&format!("sim.power {}", 100 * n)]);
        run(&mut app, &[&line]);
        until(&mut app, "the ride's client", |w| {
            w.contains_resource::<ClientState>()
        });
        for _ in 0..30 {
            let p = app.world().resource::<ClientState>().0.device_power_w();
            assert!(
                p == 0.0 || p == 100.0 * n as f64,
                "ride {n}: {p} W of another time"
            );
            frames(&mut app, 1);
        }
        // (The trainer sends its power by the clock, not in game time.)
        until(&mut app, "3 s of the ride, some with power", |w| {
            riding(w)
                && w.resource::<Recording>().recorder.duration_s() >= 3.0
                && w.resource::<ClientState>().0.state().speed > 1.0
        });
        assert_eq!(rides(&dir), (n - 1, 1), "ride {n} is being written");
        // The server's thread, the client and the renderer hold the roads,
        // the renderer and the stream the world.
        let net = Arc::downgrade(
            &app.world()
                .resource::<crate::connection::FreeRideSetup>()
                .net,
        );
        let drawn = Arc::downgrade(&app.world().resource::<PackageWorld>().set);
        assert!(net.strong_count() > 1);
        assert!(
            app.world()
                .contains_resource::<crate::world_stream::DesktopStream>()
        );
        assert!(loudest(&app, 0.5) > 0.001, "the ride is heard");
        let said = run(&mut app, &["ride.end"]);
        assert!(said.contains("back in the room"), "{said}");
        no_ride(&app);
        let w = app.world();
        assert!(!w.contains_resource::<crate::world_stream::DesktopStream>());
        assert!(!w.contains_resource::<crate::connection::SessionStart>());
        assert_eq!(net.strong_count(), 0, "ride {n}: a server or a world left");
        assert_eq!(drawn.strong_count(), 0, "ride {n}: its world is left");
        assert_eq!(rides(&dir), (n, 0), "one file per ride");
        assert!(w.resource::<Recording>().recorder.records().is_empty());
        let note = w.resource::<RoomPages>().note.clone().map(|n| n.0);
        assert!(
            note.as_deref().is_some_and(|n| n.starts_with("Ride saved")),
            "{note:?}"
        );
        // Silence once the ride's last sounds have faded.
        frames(&mut app, 5);
        loudest(&app, 6.0);
        frames(&mut app, 5);
        let left = loudest(&app, 1.0);
        assert!(left < 1e-4, "ride {n} still sounds: {left}");
        frames(&mut app, 600);
        no_ride(&app);
        entities.push(app.world().entities().count_spawned());
    }
    assert_eq!(entities[0], entities[1], "entities grow with the rides");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The room opens without a camera flight after a ride. The rider of the
/// ride is in it; one chosen during the ride, "for the next one", is.
#[test]
fn the_room_after_a_ride_has_its_rider_and_no_camera_flight() {
    let dir = temp("back-rider");
    let mut app = room(&dir);
    app.world_mut()
        .resource_mut::<crate::settings::RiderProfiles>()
        .path = Some(Arc::new(crate::room_tests::Kept));
    run(
        &mut app,
        &[
            "riders.add \"Bea Climber\" --weight 58 --bike gravel",
            "riders.select \"Bea Climber\"",
            "ride.switch --route loop",
        ],
    );
    until(&mut app, "the ride", riding);
    // Chosen in the ride: for the next one, as ever.
    run(&mut app, &["riders.select \"Ada Rider\"", "ride.end"]);
    no_ride(&app);
    let flies = |app: &App| {
        let s = app.world().resource::<WorkshopState>();
        s.scene.as_ref().unwrap().cam.flying_in()
    };
    assert!(!flies(&app), "a camera flight after a ride");
    // (Any other opening has one: this test would see it.)
    app.world_mut().resource_mut::<MenuState>().menu.hide();
    app.world_mut().resource_mut::<WorkshopState>().scene = None;
    app.update();
    assert!(flies(&app));
    let rider = |app: &App| {
        let w = app.world();
        let p = w.resource::<crate::settings::RiderProfiles>();
        (p.riding.name.clone(), w.resource::<Args>().name.clone())
    };
    assert_eq!(rider(&app).0, "Ada Rider");
    run(&mut app, &["ride.switch --route loop"]);
    until(&mut app, "the second ride", riding);
    let ada = || ("Ada Rider".to_string(), "Ada Rider".to_string());
    assert_eq!(rider(&app), ada());
    // Nothing chosen: the same rider again.
    run(&mut app, &["ride.end", "ride.switch --route loop"]);
    until(&mut app, "the third ride", riding);
    assert_eq!(rider(&app), ada());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The strip says what loads and how far; every device cancels it; the
/// cancelled load's ride never comes.
#[test]
fn cancel_gives_the_load_up_on_every_device() {
    for via in Via::ALL {
        let dir = temp(&format!("back-cancel-{via:?}"));
        let mut app = room(&dir);
        let (slow, go) = slow(&mut app);
        let mut hand = Driver::new(&mut app, via);
        for by_row in [true, false] {
            // A streamed world is an address: its route has the name.
            let (line, name) = if by_row {
                ("--route hills", "test route hills")
            } else {
                (
                    "--world http://127.0.0.1:9/grid/latest --route \"Vaduz - Malbun\"",
                    "Vaduz - Malbun",
                )
            };
            run(&mut app, &[&format!("ride.switch {line}")]);
            until(&mut app, "the load's own step", |w| {
                w.resource::<MenuView>().status.contains('%')
            });
            no_ride(&app);
            let v = view(&app);
            assert_eq!(page(&app), Some(Page::LoadingRide));
            assert_eq!(
                v.status,
                format!("{name}: loading the map round the start, 62 %")
            );
            assert_eq!(v.items, ["Cancel"]);
            assert_eq!(v.strip.unwrap().fraction, Some(0.62));
            if by_row {
                assert!(hand.pick(&mut app, "Cancel"), "{via:?}");
            } else {
                hand.back(&mut app);
            }
            frames(&mut app, 3);
            assert_eq!(page(&app), Some(Page::Room), "{via:?}: the strip is gone");
            assert!(log(&app).contains("cancelled"));
            // The load ends; nobody rides it.
            go.send(Ok(())).unwrap();
            until(&mut app, "the load's end", |w| {
                w.resource::<Gate>().running() == 0
            });
            frames(&mut app, 30);
            no_ride(&app);
            assert_eq!(page(&app), Some(Page::Room));
        }
        assert_eq!(slow.started.load(Ordering::SeqCst), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Cancel, then another ride at once: it loads beside the left-over and
/// comes in first; a third waits until one of the two has ended.
#[test]
fn another_ride_right_after_cancel() {
    let dir = temp("back-cancel-again");
    let mut app = room(&dir);
    let (slow, go) = slow(&mut app);
    let started = |n: usize| {
        let s = slow.clone();
        move |_: &World| s.started.load(Ordering::SeqCst) == n
    };
    run(&mut app, &["ride.switch --route hills"]);
    until(&mut app, "load 1", started(1));
    run(&mut app, &["ride.cancel", "ride.switch --route loop"]);
    until(&mut app, "load 2 beside it", started(2));
    // Two left-overs are not allowed: the third waits and says so.
    run(&mut app, &["ride.cancel", "ride.switch --route loop"]);
    frames(&mut app, 100);
    assert_eq!(slow.started.load(Ordering::SeqCst), 2, "a third load runs");
    assert!(
        view(&app).status.contains("waiting for the cancelled ride"),
        "{}",
        view(&app).status
    );
    go.send(Ok(())).unwrap();
    until(&mut app, "load 3", started(3));
    go.send(Ok(())).unwrap();
    go.send(Ok(())).unwrap();
    until(&mut app, "the ride", in_sight);
    assert_eq!(page(&app), None);
    assert_eq!(
        app.world().resource::<CurrentRide>().choice.describe(),
        "test route loop"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A load that fails says why in the room; after it a ride still starts.
/// Built-in routes need no network, a missing map is named.
#[test]
fn a_failed_load_says_why_in_the_room() {
    let dir = temp("back-failed");
    let mut app = room(&dir);
    let gone = dir.join("nowhere.ocwpkg");
    run(
        &mut app,
        &[&format!(
            "ride.switch --world {} --free-ride",
            gone.display()
        )],
    );
    until(&mut app, "the reason", |w| {
        w.resource::<MenuState>().menu.page() == Some(Page::NotStarted)
    });
    no_ride(&app);
    let v = view(&app);
    assert_eq!(v.title, "The ride did not start");
    assert!(v.text.join(" ").contains("nowhere"), "{:?}", v.text);
    // One that fails on the loading thread.
    let (_slow, go) = slow(&mut app);
    run(&mut app, &["ride.switch --route loop"]);
    until(&mut app, "the strip", |w| {
        w.resource::<MenuState>().menu.page() == Some(Page::LoadingRide)
    });
    go.send(Err("the map's index is damaged".into())).unwrap();
    until(&mut app, "the second reason", |w| {
        w.resource::<MenuState>().menu.page() == Some(Page::NotStarted)
    });
    assert_eq!(
        view(&app).text,
        ["Could not load the ride: the map's index is damaged"]
    );
    frames(&mut app, 20);
    assert_eq!(page(&app), Some(Page::NotStarted), "it stays until read");
    Driver::new(&mut app, Via::Keys).back(&mut app);
    assert_eq!(page(&app), Some(Page::Room), "back on the list");
    no_ride(&app);
    app.world_mut().remove_resource::<LoaderFor>();
    run(&mut app, &["ride.switch --route loop"]);
    until(&mut app, "a ride after it", riding);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A ride that ends another way while *End ride* is open (here a console
/// line) takes the page with it.
#[test]
fn an_open_page_of_the_ride_goes_with_it() {
    let dir = temp("back-page");
    let mut app = room(&dir);
    ride_for(&mut app, "ride.switch --route loop", 2.0);
    let mut hand = Driver::new(&mut app, Via::Keys);
    hand.open(&mut app);
    assert!(hand.pick(&mut app, "End ride"));
    assert_eq!(page(&app), Some(Page::EndRide));
    run(&mut app, &["ride.end room --yes"]);
    frames(&mut app, 3);
    no_ride(&app);
    assert_eq!(page(&app), Some(Page::Room));
    let _ = std::fs::remove_dir_all(&dir);
}

/// *End ride* by every device: Cancel is focused, *Back to the room* leads
/// there with the ride saved.
#[test]
fn end_ride_leads_to_the_room_on_every_device() {
    for via in Via::ALL {
        let dir = temp(&format!("back-end-{via:?}"));
        let mut app = room(&dir);
        ride_for(&mut app, "ride.switch --route loop", 2.0);
        let mut hand = Driver::new(&mut app, via);
        hand.open(&mut app);
        assert_eq!(page(&app), Some(Page::Top), "{via:?}");
        assert!(
            !hand.pick(&mut app, "Quit"),
            "{via:?}: Quit beside End ride"
        );
        assert!(hand.pick(&mut app, "End ride"), "{via:?}");
        assert_eq!(page(&app), Some(Page::EndRide));
        let v = view(&app);
        assert_eq!(v.items, ["Back to the room", "Quit the app", "Cancel"]);
        assert_eq!(v.items[v.focused], "Cancel");
        assert!(hand.pick(&mut app, "Back to the room"), "{via:?}");
        frames(&mut app, 3);
        no_ride(&app);
        assert_eq!(page(&app), Some(Page::Room));
        assert_eq!(rides(&dir), (1, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// *Quit the app* saves the ride once and ends the app.
#[test]
fn quit_the_app_saves_first() {
    let dir = temp("back-quit");
    let mut app = room(&dir);
    ride_for(&mut app, "ride.switch --route loop", 2.0);
    let mut hand = Driver::new(&mut app, Via::Keys);
    hand.open(&mut app);
    hand.pick(&mut app, "End ride");
    hand.pick(&mut app, "Quit the app");
    frames(&mut app, 1);
    assert!(app.world().resource::<Quit>().0, "{}", log(&app));
    frames(&mut app, 2);
    assert_eq!(rides(&dir), (1, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A ride whose file cannot be written is not lost: it goes on, with its
/// whole recording, and says why; ended once more it ends.
#[test]
fn a_ride_that_cannot_be_saved_goes_on() {
    let dir = temp("back-unsaved");
    let mut app = room(&dir);
    ride_for(&mut app, "ride.switch --route loop", 3.0);
    // Its folder is gone and a file is in its place: nothing can be written.
    let part = files(&dir)
        .into_iter()
        .find(|f| f.ends_with(".fit.part"))
        .expect("the ride's file");
    let folder = Path::new(&part).parent().unwrap().to_path_buf();
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::write(&folder, "in the way").unwrap();
    // Every other second as one ridden without virtual power: made anew they
    // would all be alike. (Which ones were is chance: the trainer's thread
    // sends by the clock, the ride's seconds are game time.)
    let mut rec = app.world_mut().resource_mut::<Recording>();
    for (i, v) in rec.virtual_s.iter_mut().enumerate() {
        *v = i % 2 == 1;
    }
    let before = rec.virtual_s.clone();
    assert!(before.len() >= 4, "{before:?}");
    let said = run(&mut app, &["ride.end room --yes"]);
    assert!(said.contains("could not be saved"), "{said}");
    assert!(riding(app.world()), "the ride goes on");
    let n = app.world().resource::<Recording>().recorder.records().len();
    assert!(n >= before.len(), "{n} records left of the ride");
    let v = &app.world().resource::<Recording>().virtual_s;
    assert_eq!(v.len(), n, "which of them had virtual power");
    assert_eq!(v[..before.len()], before, "as before the try");
    // The way free again, it is saved whole.
    std::fs::remove_file(&folder).unwrap();
    run(&mut app, &["ride.end room --yes"]);
    no_ride(&app);
    assert_eq!(rides(&dir), (1, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A hosted ride asks before it ends, with the number of riders; then its
/// server is gone: the guest is disconnected, the port is free.
#[test]
fn a_hosted_ride_asks_and_closes_its_server() {
    use ocw_server::net::{ClientOptions, LinkStatus, NetClient, ServerTrust};
    let dir = temp("back-host");
    let mut app = room(&dir);
    let port = free_port();
    run(
        &mut app,
        &[
            "host.plan world 0",
            "host.plan route loop",
            "host.plan bots 0",
        ],
    );
    run(
        &mut app,
        &[&format!("host start --port {port} --upnp off --voice off")],
    );
    until(&mut app, "hosting", |w| {
        w.contains_resource::<crate::ride::host::Hosting>() && in_sight(w)
    });
    // Its server rules here: no dev commands, as for any rider on it.
    let rights = |app: &App| app.world().resource::<ConsoleState>().permission;
    assert_eq!(rights(&app), Permission::User);
    // Nobody joined: no second question, but the page says what ends.
    let mut hand = Driver::new(&mut app, Via::Keys);
    hand.open(&mut app);
    hand.pick(&mut app, "End ride");
    let text = view(&app).text.join(" ");
    assert!(text.contains("nobody has joined"), "{text}");
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::Close);
    let link = app.world().resource::<crate::ride::host::Hosting>().links[0].clone();
    let link = ocw_protocol::join::JoinLink::parse(&link).unwrap();
    let trust = ServerTrust::Pinned(
        ocw_server::net::tls::parse_fingerprint(link.cert.as_deref().unwrap()).unwrap(),
    );
    let addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let guest = NetClient::connect(addr, "localhost", &trust, ClientOptions::default()).unwrap();
    guest.send(ocw_client::join::probe_hello(
        &crate::client::ClientCore::new(
            ocw_world::Route::test_loop(),
            "Cleo Sprinter".to_string(),
            ocw_core::RiderProfile::default(),
        )
        .hello(),
    ));
    let others =
        |w: &World| ocw_client::menu::room::others(w.resource::<ocw_ui::menu::MenuRideMode>().0);
    until(&mut app, "the guest", |w| others(w) == 1);

    // Asked: Cancel keeps the ride and its server.
    hand.open(&mut app);
    hand.pick(&mut app, "End ride");
    hand.pick(&mut app, "Back to the room");
    assert_eq!(page(&app), Some(Page::ConfirmEndHosted));
    let v = view(&app);
    assert_eq!(
        v.text,
        [
            "1 rider will be disconnected.",
            "Your server closes with the ride.",
            "The ride is saved first."
        ]
    );
    assert_eq!(v.items[v.focused], "Cancel");
    hand.pick(&mut app, "Cancel");
    frames(&mut app, 10);
    assert!(riding(app.world()));
    assert!(matches!(guest.status(), LinkStatus::Connected { .. }));
    assert!(std::net::UdpSocket::bind(("0.0.0.0", port)).is_err());
    app.world_mut()
        .resource_mut::<MenuState>()
        .queue(Action::Close);

    // The console asks the same; yes ends it.
    run(&mut app, &["ride.end"]);
    assert_eq!(page(&app), Some(Page::ConfirmEndHosted));
    assert!(hand.pick(&mut app, "End it for everyone"));
    frames(&mut app, 3);
    no_ride(&app);
    assert!(
        !app.world()
            .contains_resource::<crate::ride::host::Hosting>()
    );
    assert_eq!(rights(&app), Permission::Dev, "the rider's own app again");
    let t = Instant::now();
    while matches!(guest.status(), LinkStatus::Connected { .. }) {
        assert!(t.elapsed() < AT_MOST, "the guest rides on");
        guest.receive();
        std::thread::sleep(Duration::from_millis(5));
    }
    let t = Instant::now();
    while std::net::UdpSocket::bind(("0.0.0.0", port)).is_err() {
        assert!(t.elapsed() < AT_MOST, "the port stays open");
        std::thread::sleep(Duration::from_millis(5));
    }
    // The room can host again on it.
    run(
        &mut app,
        &[&format!("host start --port {port} --upnp off --voice off")],
    );
    until(&mut app, "hosting again", |w| {
        w.contains_resource::<crate::ride::host::Hosting>() && riding(w)
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// A host start given up while its course loads closes its port.
#[test]
fn cancelling_a_host_start_closes_the_port() {
    let dir = temp("back-host-cancel");
    let mut app = room(&dir);
    let (_slow, go) = slow(&mut app);
    let port = free_port();
    run(
        &mut app,
        &[
            "host.plan world 0",
            &format!("host start --port {port} --upnp off --voice off"),
        ],
    );
    until(&mut app, "the strip", |w| {
        w.resource::<MenuState>().menu.page() == Some(Page::LoadingRide)
    });
    assert!(std::net::UdpSocket::bind(("0.0.0.0", port)).is_err());
    run(&mut app, &["ride.cancel"]);
    go.send(Ok(())).unwrap();
    let t = Instant::now();
    while std::net::UdpSocket::bind(("0.0.0.0", port)).is_err() {
        assert!(t.elapsed() < AT_MOST, "the port stays open");
        frames(&mut app, 1);
    }
    frames(&mut app, 30);
    no_ride(&app);
    // A port in use is said in the room.
    let _taken = std::net::UdpSocket::bind(("0.0.0.0", port)).unwrap();
    run(
        &mut app,
        &[&format!("host start --port {port} --upnp off --voice off")],
    );
    assert_eq!(page(&app), Some(Page::NotStarted));
    assert!(view(&app).text.join(" ").contains("in use"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Leaving a shared ride that began in the room leads back to it.
#[test]
fn leaving_a_shared_ride_leads_to_the_room() {
    let (addr, cert, stop, server) = crate::connection::tests::remote_server(0);
    let dir = temp("back-leave");
    let mut app = room(&dir);
    run(&mut app, &[&format!("join {addr} --cert {cert}")]);
    until(&mut app, "the shared ride", |w| {
        riding(w) && w.resource::<Args>().server.is_some()
    });
    let said = run(&mut app, &["leave"]);
    assert!(
        said.contains("left the shared ride: back in the room"),
        "{said}"
    );
    no_ride(&app);
    assert!(app.world().resource::<Args>().server.is_none());
    let rejoin = app.world().resource::<crate::reconnect::Rejoin>();
    assert!(rejoin.link.is_none(), "it would join again");
    let rights = app.world().resource::<ConsoleState>().permission;
    assert_eq!(rights, Permission::Dev);
    // The next ride is alone again.
    run(&mut app, &["ride.switch --route loop"]);
    until(&mut app, "a ride alone", riding);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A small map with a route of 3 km that ends ("Long Road Out"); the
/// options that ride it.
fn open_route(dir: &Path) -> [String; 4] {
    std::fs::create_dir_all(dir).unwrap();
    let mut pkg = crate::world_stream::tests::package();
    // The long road in two pieces, so that the route has two steps.
    let mut g = (**pkg.graph.as_ref().unwrap()).clone();
    let mut far = g.edges[0].clone();
    g.edges[0].points[1] = [1700.0, 500.0];
    far.points[0] = [1700.0, 500.0];
    far.id = ocw_world::graph::EdgeId(2);
    (far.from, far.to) = (g.edges[0].to, ocw_world::graph::VertexId(2));
    g.vertices.insert(1, [1700.0, 500.0]);
    g.edges.push(far);
    pkg.graph = Some(Arc::new(g));
    pkg.routes = vec![ocw_world::GraphRoute {
        name: "Long Road Out".into(),
        steps: [(1, 100.0, 1600.0), (2, 0.0, 1500.0)]
            .map(|(id, from_m, to_m)| ocw_world::RouteStep::Edge {
                id: ocw_world::graph::EdgeId(id),
                from_m,
                to_m,
            })
            .into(),
        is_loop: false,
        off_road: Default::default(),
    }];
    let file = dir.join("streamtown.ocwpkg");
    std::fs::write(&file, pkg.to_bytes()).unwrap();
    [
        "--world".into(),
        file.display().to_string(),
        "--route".into(),
        "Long Road Out".into(),
    ]
}

/// A few metres before the end of [`open_route`]'s route.
fn finish(app: &mut App) {
    run(app, &["teleport 2.97"]);
}

/// The end card at a route's end: the ride's numbers, once; *Ride again*
/// rides the same with a new recording, *Back to the room* leads there.
#[test]
fn the_end_card_comes_at_the_routes_end() {
    let dir = temp("back-card");
    let mut app = room(&dir);
    let [_, world, _, route] = open_route(&dir);
    let line = format!("ride.switch --world {world} --route \"{route}\"");
    run(&mut app, &["sim.power 300"]);
    ride_for(&mut app, &line, 2.0);
    finish(&mut app);
    let card = |w: &World| w.resource::<MenuState>().menu.page() == Some(Page::RideEnded);
    until(&mut app, "the end card", card);
    let v = view(&app);
    assert_eq!(v.title, "You finished the route");
    assert!(v.text[0].contains(" km in "), "{:?}", v.text);
    assert!(
        v.text.iter().any(|t| t.starts_with("Power ")),
        "{:?}",
        v.text
    );
    assert_eq!(v.items, ["Back to the room", "Ride again", "Ride on"]);
    // It comes by itself: a key pressed just then does not end the ride.
    assert_eq!(v.items[v.focused], "Ride on");
    // Ride on: it does not come back.
    let mut hand = Driver::new(&mut app, Via::Pad);
    hand.back(&mut app);
    assert_eq!(page(&app), None);
    frames(&mut app, 100);
    assert_eq!(page(&app), None, "once per ride");
    // Again, to its end, then back.
    run(&mut app, &["ride.restart"]);
    until(&mut app, "the first ride's file", |_| rides(&dir).0 == 1);
    until(&mut app, "the second ride", |w| {
        riding(w) && w.resource::<Recording>().recorder.duration_s() >= 2.0
    });
    finish(&mut app);
    until(&mut app, "the second card", card);
    assert!(hand.pick(&mut app, "Ride again"));
    until(&mut app, "the second ride's file", |_| rides(&dir).0 == 2);
    until(&mut app, "the third ride", |w| {
        riding(w) && w.resource::<Recording>().recorder.duration_s() >= 2.0
    });
    assert_eq!(
        app.world().resource::<CurrentRide>().choice.describe(),
        "streamtown, route Long Road Out"
    );
    finish(&mut app);
    until(&mut app, "the third card", card);
    assert!(hand.pick(&mut app, "Back to the room"));
    frames(&mut app, 3);
    no_ride(&app);
    assert_eq!(rides(&dir), (3, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A kiosk never stops: with its own options (and `--start-room` beside
/// them) a ride that reaches its end goes on, no card, no room, *Quit* in
/// the menu, leaving nothing.
#[test]
fn the_kiosks_ride_goes_on_at_its_end() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../scripts/kiosk-show.args"
    ))
    .unwrap();
    let kiosk: Vec<String> = crate::argsfile::split(&text).unwrap();
    assert!(kiosk.iter().any(|a| a == "--no-hearts"), "{kiosk:?}");
    for with_room in [false, true] {
        let dir = temp(&format!("back-kiosk-{with_room}"));
        let route = open_route(&dir.join("map"));
        let mut start: Vec<&str> = kiosk.iter().map(String::as_str).collect();
        start.extend(route.iter().map(String::as_str));
        if with_room {
            start.push("--start-room");
        }
        let mut app = app_with(&dir, &start);
        assert_eq!(*app.world().resource::<RoomAccess>(), RoomAccess::Never);
        until(&mut app, "the ride", riding);
        finish(&mut app);
        until(&mut app, "the route's end", |w| {
            w.resource::<ClientState>().0.route_to_go_m() == Some(0.0)
        });
        for _ in 0..500 {
            app.update();
        }
        assert_eq!(page(&app), None, "an end card in a kiosk");
        assert!(riding(app.world()));
        let said = run(&mut app, &["ride.end room --yes", "menu open"]);
        assert!(said.contains("no start room"), "{said}");
        assert!(riding(app.world()));
        assert_eq!(view(&app).items.last().unwrap(), "Quit");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Which starts have the room: a plain one opens there, one that rides at
/// once may end there, a kiosk, VR and a portrait never.
#[test]
fn every_start_but_the_kiosk_has_the_room() {
    use clap::Parser;
    let access = |a: &[&str]| {
        crate::ride::room::access(&Args::parse_from(
            std::iter::once("ocw-desktop").chain(a.iter().copied()),
        ))
    };
    use RoomAccess::*;
    assert_eq!(access(&[]), Home);
    assert_eq!(access(&["--virtual"]), Home);
    assert_eq!(access(&["--route", "hills"]), Asked);
    assert_eq!(access(&["--screenshot", "s.jpg"]), Asked);
    assert_eq!(access(&["--no-hearts"]), Never);
    assert_eq!(access(&["--vr"]), Never);
    assert_eq!(access(&["--portrait", "p.png"]), Never);
    assert_eq!(access(&["--start-room"]), Home);
    assert_eq!(access(&["--start-room", "--route", "hills"]), Asked);
    assert_eq!(access(&["--start-room", "--no-hearts"]), Never);
    assert_eq!(access(&["--start-room", "--vr-sim"]), Never);
}

/// A route named at the start rides at once: no end card, but *End ride*
/// leads to the room when asked; the ride after it is the room's.
#[test]
fn a_named_route_has_no_end_card_but_a_way_to_the_room() {
    let dir = temp("back-asked");
    let route = open_route(&dir.join("map"));
    let mut start = vec!["--start-room"];
    start.extend(route.iter().map(String::as_str));
    let mut app = app_with(&dir, &start);
    as_in_the_app(&mut app, &dir);
    until(&mut app, "the ride", riding);
    finish(&mut app);
    until(&mut app, "the route's end", |w| {
        w.resource::<ClientState>().0.route_to_go_m() == Some(0.0)
    });
    frames(&mut app, 200);
    assert_eq!(page(&app), None, "opened by itself");
    run(&mut app, &["ride.end"]);
    no_ride(&app);
    assert_eq!(*app.world().resource::<RoomAccess>(), RoomAccess::Home);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Quitting while a ride loads ends the app at once: it does not wait for
/// the load.
#[test]
fn quitting_while_a_ride_loads_does_not_wait_for_it() {
    let dir = temp("back-quit-load");
    let mut app = room(&dir);
    let (slow, go) = slow(&mut app);
    run(&mut app, &["ride.switch --route hills"]);
    until(&mut app, "the load", |_| {
        slow.started.load(Ordering::SeqCst) == 1
    });
    // The load takes longer than any quitting.
    let load = Duration::from_secs(30);
    let t = Instant::now();
    std::thread::spawn(move || {
        std::thread::sleep(load);
        drop(go);
    });
    run(&mut app, &["ride.end quit"]);
    assert!(app.world().resource::<Quit>().0);
    drop(app);
    assert!(t.elapsed() < load, "it waited for the load");
    assert_eq!(rides(&dir), (0, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

pub(crate) fn free_port() -> u16 {
    let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    s.local_addr().unwrap().port()
}

/// The file of the ride being written cannot be finished: a folder has its
/// name. The ride's unfinished file stays where it is.
fn block(app: &App) {
    let target = app
        .world()
        .resource::<crate::ride_file::RideFile>()
        .target()
        .expect("the ride's file")
        .clone();
    std::fs::create_dir_all(target.fit().join("in-the-way")).unwrap();
}

/// How many `.fit` and `.fit.part` files the activities hold.
fn kept(dir: &Path) -> (usize, usize) {
    rides(&dir.join("activities"))
}

/// A ride whose end could not be written the first time and could the
/// second is one ride on the disk: its first unfinished file is gone, so
/// the next start has nothing to recover.
#[test]
fn a_ride_saved_at_the_second_try_is_one_file() {
    let dir = temp("back-second-try");
    let mut app = room(&dir);
    ride_for(&mut app, "ride.switch --route loop", 2.0);
    block(&app);
    let said = run(&mut app, &["ride.end room --yes"]);
    assert!(said.contains("could not be saved"), "{said}");
    assert!(riding(app.world()));
    until(&mut app, "the ride goes on in another file", |w| {
        let r = &w.resource::<Recording>().recorder;
        r.duration_s() >= 4.0
            && w.resource::<crate::ride_file::RideFile>()
                .target()
                .is_some()
    });
    assert_eq!(kept(&dir), (0, 1), "two unfinished files of one ride");
    run(&mut app, &["ride.end room --yes"]);
    no_ride(&app);
    assert_eq!(kept(&dir), (1, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A ride ended without being saved keeps its unfinished file for the next
/// start, also when another ride follows, whatever the clock says.
#[test]
fn an_unsaved_rides_file_stays_for_the_next_start() {
    let dir = temp("back-unsaved-file");
    let mut app = room(&dir);
    clock_stands(&mut app);
    ride_for(&mut app, "ride.switch --route loop", 2.0);
    block(&app);
    run(&mut app, &["ride.end room --yes"]);
    until(&mut app, "another file", |w| {
        w.resource::<crate::ride_file::RideFile>()
            .target()
            .is_some()
    });
    block(&app);
    let said = run(&mut app, &["ride.end room --yes"]);
    assert!(said.contains("The ride could not be saved:"), "{said}");
    no_ride(&app);
    assert_eq!(kept(&dir), (0, 1));
    ride_for(&mut app, "ride.switch --route loop", 2.0);
    assert_eq!(began(&app), Some(SECOND));
    assert_eq!(kept(&dir), (0, 2), "the unsaved ride's file is gone");
    run(&mut app, &["ride.end"]);
    no_ride(&app);
    assert_eq!(kept(&dir), (1, 1));
    let _ = std::fs::remove_dir_all(&dir);
}

/// "End it again to end it without saving" is about that ride only: after
/// it was saved another way, the first try to end the next one keeps it,
/// whatever the clock says.
#[test]
fn a_failed_save_says_nothing_about_a_later_ride() {
    for next in ["ride.switch --route hills", "ride.restart"] {
        let dir = temp("back-later-ride");
        let mut app = room(&dir);
        clock_stands(&mut app);
        ride_for(&mut app, "ride.switch --route loop", 2.0);
        block(&app);
        run(&mut app, &["ride.end room --yes"]);
        assert!(riding(app.world()));
        frames(&mut app, 5);
        run(&mut app, &[next]);
        until(&mut app, "the first ride's file", |_| kept(&dir).0 == 1);
        until(&mut app, "the next ride", |w| {
            riding(w)
                && w.resource::<ocw_ui::menu::MenuState>()
                    .menu
                    .page()
                    .is_none()
                && (2.0..60.0).contains(&w.resource::<Recording>().recorder.duration_s())
                && w.resource::<crate::ride_file::RideFile>()
                    .target()
                    .is_some()
        });
        assert_eq!(began(&app), Some(SECOND));
        block(&app);
        run(&mut app, &["ride.end room --yes"]);
        assert!(
            riding(app.world()),
            "{next}: ended unsaved at the first try"
        );
        assert!(
            !app.world()
                .resource::<Recording>()
                .recorder
                .records()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// *End ride* does not promise to save a ride that is too short to be kept.
#[test]
fn end_ride_says_when_the_ride_is_too_short() {
    let dir = temp("back-short");
    let mut app = room(&dir);
    run(
        &mut app,
        &[
            "set activities.min_duration 5",
            "set activities.min_distance 1000",
        ],
    );
    ride_for(&mut app, "ride.switch --route loop", 2.0);
    let mut hand = Driver::new(&mut app, Via::Keys);
    hand.open(&mut app);
    hand.pick(&mut app, "End ride");
    let text = |app: &App| view(app).text.join(" ");
    assert_eq!(
        text(&app),
        "The ride is still short (under 5 min and 1 km): it is not saved."
    );
    run(&mut app, &["set activities.min_duration 0"]);
    assert_eq!(text(&app), "The ride is saved first.");
    run(&mut app, &["set activities.min_duration 5", "ride.end"]);
    no_ride(&app);
    let note = app.world().resource::<RoomPages>().note.clone().unwrap().0;
    assert_eq!(
        note,
        "Short ride \u{2013} not saved (under 5 min and 1 km)."
    );
    assert_eq!(rides(&dir), (0, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// What runs beside a hosted ride ends with it: the voice server's process
/// and the ports on the router.
#[cfg(unix)]
#[test]
fn a_hosted_rides_voice_server_and_router_ports_end_with_it() {
    use crate::ride::tests::{fake_host_services, fake_voice_runs};
    let dir = temp("back-host-services");
    let mut app = room(&dir);
    let fake = dir.join("services");
    let (table, _) = fake_host_services(app.world_mut(), &fake);
    run(
        &mut app,
        &[
            "host.plan world 0",
            "host.plan route loop",
            "host.plan bots 0",
            &format!("host start --port {}", free_port()),
        ],
    );
    until(&mut app, "hosting", |w| {
        w.contains_resource::<crate::ride::host::Hosting>() && riding(w)
    });
    assert!(fake_voice_runs(&fake));
    assert!(!table.lock().unwrap().is_empty());
    run(&mut app, &["ride.end room --yes"]);
    no_ride(&app);
    until(&mut app, "the voice server's and the router's end", |_| {
        !fake_voice_runs(&fake) && table.lock().unwrap().is_empty()
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// A shared ride lost and left while the app tries to join again: nothing
/// is tried any more in the room.
#[test]
fn leaving_ends_the_tries_to_join_again() {
    use crate::reconnect::Rejoin;
    let (addr, cert, stop, server) = crate::connection::tests::remote_server(0);
    let dir = temp("back-rejoin");
    let mut app = room(&dir);
    run(&mut app, &[&format!("join {addr} --cert {cert}")]);
    until(&mut app, "the shared ride", |w| {
        riding(w) && w.resource::<Args>().server.is_some()
    });
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    until(&mut app, "the tries to join again", |w| {
        w.resource::<Rejoin>().flow.active()
    });
    run(&mut app, &["leave"]);
    no_ride(&app);
    let quiet = |app: &App| {
        let r = app.world().resource::<Rejoin>();
        assert!(!r.flow.active() && r.link.is_none() && r.info.is_none());
    };
    quiet(&app);
    frames(&mut app, 300);
    quiet(&app);
    no_ride(&app);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The host rides on to a world this rider refuses, and the disk is full:
/// the ride cannot go on, so it ends in the room all the same, which says
/// why.
#[test]
fn a_ride_that_cannot_go_on_ends_even_unsaved() {
    let (addr, cert, stop, server) = crate::connection::tests::remote_server(0);
    let dir = temp("back-no-way");
    let mut app = room(&dir);
    ride_for(&mut app, &format!("join {addr} --cert {cert}"), 2.0);
    block(&app);
    run(&mut app, &["world leave"]);
    no_ride(&app);
    let note = app.world().resource::<RoomPages>().note.clone().unwrap().0;
    assert_eq!(note, ocw_client::world_trust::leave_message("its world"));
    assert_eq!(kept(&dir), (0, 1), "its file is there for the next start");
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// What the app keeps for a ride beside its client and world goes with it,
/// also where nothing is recorded: a Strava recording ends and is written,
/// the ride's cover, its folder for photos and its drawn scene go.
#[test]
fn the_rides_belongings_go_with_it() {
    use crate::strava::recording::StravaRec;
    let dir = temp("back-belongings");
    let mut app = app_with(&dir, &["--start-room", "--record", "false"]);
    as_in_the_app(&mut app, &dir);
    run(&mut app, &["ride.switch --route loop"]);
    until(&mut app, "the ride", riding);
    run(&mut app, &["strava.record start"]);
    frames(&mut app, 200);
    assert!(app.world().resource::<StravaRec>().0.is_recording());
    let mut hand = Driver::new(&mut app, Via::Keys);
    hand.open(&mut app);
    hand.pick(&mut app, "End ride");
    assert_eq!(view(&app).text, ["The ride is not recorded."]);
    let w = app.world_mut();
    let folder = crate::activities::SessionFolder::new(
        &w.resource::<crate::activities::ActivitiesFolder>().clone(),
        1_796_810_700,
        0,
        Some("Test Loop"),
    );
    w.insert_resource(folder.clone());
    // Ended before the ride's cover went.
    crate::ride::room::cover(w);
    let scene = |w: &World| {
        w.get_resource::<ocw_render::late::SceneGeneration>()
            .map(|g| g.0)
    };
    let before = scene(w);
    run(&mut app, &["ride.end"]);
    no_ride(&app);
    let w = app.world();
    assert!(!w.resource::<StravaRec>().0.is_recording());
    let strava = files(&dir.join("rides/strava"));
    assert_eq!(
        strava.iter().filter(|f| f.ends_with(".fit")).count(),
        1,
        "{strava:?}"
    );
    assert!(!w.contains_resource::<ocw_ui::start_cover::StartCover>());
    // Photos of the room go to a folder of their own.
    let now = w.get_resource::<crate::activities::SessionFolder>();
    assert_ne!(now, Some(&folder));
    assert!(scene(w) > before, "the ride's scene is still drawn");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The end card waits while an event's results are on the screen.
#[test]
fn the_end_card_comes_after_the_results() {
    let dir = temp("back-results");
    let mut app = room(&dir);
    let [_, world, _, route] = open_route(&dir);
    let line = format!("ride.switch --world {world} --route \"{route}\"");
    run(&mut app, &["sim.power 400"]);
    ride_for(&mut app, &line, 1.0);
    run(&mut app, &["event race --bots 0 --km 0.1"]);
    let results = |w: &World| {
        let c = &w.resource::<ClientState>().0;
        c.results_showing(crate::recording::game_now(w))
    };
    until(&mut app, "the results", results);
    finish(&mut app);
    until(&mut app, "the route's end", |w| {
        w.resource::<ClientState>().0.route_to_go_m() == Some(0.0)
    });
    frames(&mut app, 100);
    assert!(results(app.world()), "still there");
    assert_eq!(page(&app), None, "the card lies over the results");
    run(&mut app, &["event dismiss"]);
    until(&mut app, "the end card", |w| {
        w.resource::<MenuState>().menu.page() == Some(Page::RideEnded)
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// The page *The ride did not start* for every other way into a ride: a
/// join that fails, one whose server goes while the course loads, the
/// public server, a host start whose course does not load.
#[test]
fn every_way_into_a_ride_says_why_it_failed() {
    use crate::ride::public::PublicFetcher;
    let dir = temp("back-failed-ways");
    let mut app = room(&dir);
    let not_started = |w: &World| w.resource::<MenuState>().menu.page() == Some(Page::NotStarted);
    let said = |app: &mut App, what: &str, words: &str| {
        until(app, what, not_started);
        let text = view(app).text.join(" ");
        assert!(text.contains(words), "{what}: {text}");
        no_ride(app);
        app.world_mut()
            .resource_mut::<MenuState>()
            .queue(Action::Close);
        frames(app, 3);
        assert_eq!(page(app), Some(Page::Room));
    };
    let (addr, cert, stop, server) = crate::connection::tests::remote_server(0);
    // Another server's certificate.
    run(
        &mut app,
        &[&format!("join {addr} --cert {}", "ab".repeat(32))],
    );
    said(&mut app, "a refused join", "certificate");
    // The server ends while the course loads.
    let (_slow, go) = slow(&mut app);
    run(&mut app, &[&format!("join {addr} --cert {cert}")]);
    until(&mut app, "the course's load", |w| {
        w.resource::<RoomPages>()
            .loading
            .as_ref()
            .is_some_and(|l| l.fraction.is_some())
    });
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    said(&mut app, "a server gone", "connection ended");
    assert!(
        app.world().resource::<Gate>().running() > 0,
        "still loading"
    );
    go.send(Ok(())).unwrap();
    until(&mut app, "the load's end", |w| {
        w.resource::<Gate>().running() == 0
    });
    frames(&mut app, 20);
    assert_eq!(page(&app), Some(Page::Room), "nobody takes its result");
    // The public server does not answer; its answer has no usable link.
    app.insert_resource(PublicFetcher(Arc::new(|_: &str| {
        Err("https://rides.example.org/join.json: connection refused".into())
    })));
    run(&mut app, &["join public"]);
    said(&mut app, "no public server", "connection refused");
    // A host start.
    run(
        &mut app,
        &[
            "host.plan world 0",
            &format!("host start --port {} --upnp off --voice off", free_port()),
        ],
    );
    until(&mut app, "the hosted course's load", |w| {
        w.resource::<MenuState>().menu.page() == Some(Page::LoadingRide)
    });
    go.send(Err("the map's index is damaged".into())).unwrap();
    said(&mut app, "a hosted course", "index is damaged");
    let _ = std::fs::remove_dir_all(&dir);
}

/// *Cancel* stops a load that runs: over the network no file is asked for
/// after the one under way, and a map on this computer stops at the tiles.
#[test]
fn a_cancelled_load_reads_nothing_more() {
    use crate::ride::progress::{CANCELLED, Progress, with};
    let dir = temp("back-cancel-net");
    let mut app = room(&dir);
    let (site, url, _) = crate::ride::tests::grid_site(&mut app, &dir.join("grid"), "made-up-1");
    let line = format!("ride.switch --world \"{url}\" --free-ride");
    site.set_delay_ms(150);
    run(&mut app, &[&line]);
    until(&mut app, "the second file", |_| site.log().len() >= 2);
    run(&mut app, &["ride.cancel"]);
    let asked = site.log().len();
    until(&mut app, "the load's end", |w| {
        w.resource::<Gate>().running() == 0
    });
    std::thread::sleep(Duration::from_millis(400));
    let all = site.log().len();
    assert!(all <= asked + 1, "{} more files", all - asked);
    // The whole ride needs more than that (else this shows nothing).
    site.set_delay_ms(0);
    run(&mut app, &[&line]);
    until(&mut app, "the ride", riding);
    assert!(
        site.log().len() > all + 3,
        "{} of {}",
        all,
        site.log().len()
    );

    let [_, world, _, route] = open_route(&dir.join("map"));
    let mut args = app.world().resource::<Args>().clone();
    args.world = Some(world);
    args.route = Some(route);
    let load = |p: &Progress| with(p, || crate::ride::setup::build(&args)).map(|_| ());
    load(&Progress::default()).unwrap();
    let off = Progress::default();
    off.cancel();
    assert_eq!(load(&off), Err(CANCELLED.into()));
    let _ = std::fs::remove_dir_all(&dir);
}
