//! The menu and console walk in the desktop app (spec 11.4.3 T6): the
//! shared menu walked from the top page by the keys only, a gamepad only
//! and touch only (`ocw_ui::menu_walk`), every page of the model where
//! [`ocw_ui::menu_walk::expect`] says, every row's line a registered
//! command; every console command's `--help` and one run without
//! arguments, without a panic. Headless: the stepped local server, the
//! virtual trainer, no window, temporary folders.

use std::path::{Path, PathBuf};
use std::time::Duration;

use bevy::input::touch::TouchInput;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use clap::Parser;
use ocw_client::menu::model::Platform;
use ocw_render::RideView;
use ocw_render::console::{ConsoleCorePlugin, ConsoleState, Permission};
use ocw_ui::menu_walk::{self, Via};
use ocw_world::Route;

use crate::Args;

/// A temporary folder for one app (rides, config, account, data).
pub(crate) fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ocw-walk-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    dir
}

/// A system without pkexec (the console walk runs `ant.access` too).
struct NoPkexec;

impl crate::ant_access::Runner for NoPkexec {
    fn find(&self, _: &str) -> Option<PathBuf> {
        None
    }
    fn run(&self, _: &Path, _: &[String]) -> std::io::Result<Option<i32>> {
        panic!("pkexec must not run in tests");
    }
}

/// The desktop's plugins as far as they run without a window, on the
/// test loop, with everything they write in `dir`.
fn app(dir: &Path) -> App {
    app_with(dir, &["--start-choice", "local"])
}

/// [`app`] with its start options: a ride, or `--start-room` (spec 3.2.8).
/// Set up as `main` does it.
pub(crate) fn app_with(dir: &Path, start: &[&str]) -> App {
    let mut v = vec!["--virtual"];
    v.extend_from_slice(start);
    app_built(dir, &v, |_| ())
}

/// [`app_with`] without its trainer, with what `before` adds before the
/// plugins.
pub(crate) fn app_built(dir: &Path, start: &[&str], before: impl FnOnce(&mut App)) -> App {
    let capture = dir.join("capture");
    let cache = dir.join("no-cache");
    let mut argv = vec![
        "ocw-desktop",
        "--bots",
        "0",
        "--capture",
        capture.to_str().unwrap(),
        // An empty world cache: the World list is the test routes only.
        "--world-cache",
        cache.to_str().unwrap(),
    ];
    argv.extend_from_slice(start);
    let args = Args::parse_from(argv);
    let mode = crate::start::start_mode(&args);
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            20,
        )))
        .add_message::<AppExit>()
        .add_message::<TouchInput>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        // The bridge's QR code is an image.
        .init_resource::<Assets<Image>>()
        .insert_resource(args.clone())
        .insert_resource(crate::connection::Ghosts(None))
        // One rider profile (the Riders list has its page).
        .insert_resource(crate::settings::RiderProfiles {
            riders: ocw_client::riders::Riders {
                active: Some("Ada Rider".into()),
                riders: vec![ocw_client::riders::Rider {
                    name: "Ada Rider".into(),
                    ..Default::default()
                }],
            },
            path: None,
            riding: Default::default(),
        })
        // Install access for the ANT stick never reaches pkexec.
        .insert_resource(crate::devices::AntAccess {
            runner: std::sync::Arc::new(NoPkexec),
            path: dir.join("udev-rule"),
        });
    let setup = (mode != crate::start::StartMode::Room)
        .then(|| crate::ride::setup::build(&args).expect("the test route"));
    crate::start::insert_start(app.world_mut(), setup);
    if app.world().contains_resource::<crate::ride::CurrentRide>() {
        // The walks ride the test loop.
        app.insert_resource(RideView::new(Route::test_loop()));
    }
    before(&mut app);
    app.add_plugins((
        crate::settings::SettingsPlugin,
        crate::connection::ConnectionPlugin {
            route: Route::test_loop(),
        },
        crate::devices::DevicesPlugin,
        crate::input::InputPlugin,
        crate::god::GodPlugin,
        crate::recording::RecordingPlugin {
            dir: Some(dir.join("rides")),
        },
        crate::strava::StravaPlugin {
            config_dir: Some(dir.join("config")),
            ignore_env: true,
            // No network: the stand-in answers.
            fake_strava: true,
        },
        crate::home::HomePlugin {
            home: Some(crate::home::Home::under(&dir.join("home"))),
        },
        crate::activities::ActivitiesPlugin,
        crate::restart::RestartPlugin,
        // The null output (`--capture`): no sound device.
        crate::audio::GameAudioPlugin {
            backend: args.audio_backend(),
        },
        crate::bridge::BridgePlugin,
    ))
    .add_plugins((
        crate::menu::MenuPlugin,
        crate::workout::WorkoutPlugin,
        crate::ride::RidePlugin,
        crate::voice::VoicePlugin,
        crate::timemachine::TimeMachinePlugin,
        crate::weather::WeatherPlugin,
        crate::workshop::WorkshopPlugin,
        crate::riders_page::RidersPagePlugin,
        crate::account::AccountPlugin {
            issuer: None,
            file: Some(dir.join("account.toml")),
            open_url: Some(|_| Ok(())),
            data_dir: Some(dir.join("data")),
        },
        crate::start::StartPlugin,
    ));
    app.world_mut().resource_mut::<ConsoleState>().permission = Permission::Dev;
    for _ in 0..5 {
        app.update();
    }
    app
}

/// The walk by `via` and its verdict; the lines checked against the
/// registered commands.
fn walk(via: Via) -> menu_walk::Walk {
    let dir = temp(&format!("menu-{via:?}"));
    let mut app = app(&dir);
    let w = menu_walk::walk(&mut app, via);
    let names = menu_walk::command_names(&mut app);
    let mut fails = menu_walk::verdict(&w, Platform::Desktop, via);
    for line in &w.lines {
        let first = line.split_whitespace().next().unwrap_or_default();
        if !names.iter().any(|n| n == first) {
            fails.push(format!("a row runs {line:?}: no command {first:?}"));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        fails.is_empty(),
        "{} problems:\n{}\n(reached {} pages, {} lines, {} inputs)\nthe walk:\n{}",
        fails.len(),
        fails.join("\n"),
        w.reached.len(),
        w.lines.len(),
        w.inputs,
        w.trace.join("\n")
    );
    println!(
        "desktop by {via:?}: {} pages reached, {} linked, {} lists turned, {} lines, {} inputs",
        w.reached.len(),
        w.linked.len(),
        w.turned,
        w.lines.len(),
        w.inputs
    );
    w
}

#[test]
fn menu_walk_desktop_by_keys() {
    walk(Via::Keys);
}

#[test]
fn menu_walk_desktop_by_pad() {
    walk(Via::Pad);
}

#[test]
fn menu_walk_desktop_by_touch() {
    walk(Via::Touch);
}

/// Spec 14I (v-next): every page by the VR controllers alone (the
/// desktop's OpenXR mode: the menu button, the left stick's flicks, A or
/// its click, B, the grips).
#[test]
fn menu_walk_desktop_by_vr() {
    walk(Via::Vr);
}

/// Spec 14I: the left menu button (`/user/hand/left/input/menu/click` →
/// `Input::Menu`) opens the menu and closes it again.
#[test]
fn the_left_menu_button_opens_and_closes_the_menu_in_vr() {
    let dir = temp("vr-menu");
    let mut app = app(&dir);
    let problems = menu_walk::vr_menu_button(&mut app);
    assert!(problems.is_empty(), "{problems:?}");
    assert!(ocw_xr::controllers::BINDINGS.iter().any(|b| {
        b.input == ocw_xr::controllers::Input::Menu && b.path == "/user/hand/left/input/menu/click"
    }));
}

/// Spec 14I stage 2: the VR laser pointer in the desktop's menu (the
/// OpenXR mode's path through the shared pointer and controller gamepad):
/// the dot focuses, a pull opens a page, a drag steps a value, the right
/// stick neither rides nor moves the focus while the menu is open.
#[test]
fn the_laser_pointer_selects_in_the_desktop_menu() {
    let dir = temp("vr-laser");
    let mut app = app(&dir);
    let problems = menu_walk::vr_laser(&mut app);
    assert!(problems.is_empty(), "{problems:#?}");
}

/// Spec 3.2 H3: the navi's screens and fields set in the menu by each
/// device – N then shows exactly those, also after a restart with the
/// saved `ocw.toml` text.
#[test]
fn the_navi_shows_what_the_menu_was_told_to() {
    use ocw_ui::settings::{UserSettings, memory::MemoryStore};
    for via in Via::ALL {
        let dir = temp(&format!("navi-{via:?}"));
        let mem = MemoryStore::default();
        let start = || {
            let mut app = app(&dir);
            let (us, warnings) = UserSettings::load(Some(Box::new(mem.clone())));
            assert!(warnings.is_empty(), "{warnings:?}");
            let lines = us.startup_commands(Platform::Desktop);
            app.insert_resource(us);
            // As `main` does at the start.
            let mut console = app.world_mut().resource_mut::<ConsoleState>();
            for l in lines {
                console.queue(l);
            }
            app.update();
            app
        };
        let mut first = start();
        let mut problems = menu_walk::set_up_navi(&mut first, via);
        problems.extend(menu_walk::check_navi(&mut first));
        drop(first);
        problems.extend(
            menu_walk::check_navi(&mut start())
                .into_iter()
                .map(|p| format!("after the restart: {p}")),
        );
        // The VR bike computer with the same settings (H4).
        problems.extend(
            menu_walk::check_vr_computer(&mut start())
                .into_iter()
                .map(|p| format!("in VR: {p}")),
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert!(problems.is_empty(), "{via:?}: {problems:#?}");
    }
}

/// Pages of a ride's menu alone: the start room's list has no row for them.
/// (Strava's page has a row there; by touch the Settings' tabs do not turn.)
const RIDE_ONLY: &[&str] = &[
    "Top ",
    "Ride ",
    "Events ",
    "Navi ",
    "Confirm",
    "EndRide ",
    "Sub(WorldHome)",
    "Sub(PlacesNear)",
    "Sub(PlacesFeatured)",
    "Sub(PlacesRecent)",
    "Sub(PlaceInfo)",
    "Sub(Weather",
    "Sub(Routes)",
    "Sub(Rides)",
    "Sub(GpxImport)",
    "Sub(Workouts)",
    "Sub(TimeMachine)",
    "Sub(Calendar",
    "Sub(Season)",
    "Sub(RiderList)",
    "Sub(EventRules)",
    "Sub(EventIncidents)",
    "Sub(Traffic",
    "Sub(Strava",
];

/// The walk in the start room (spec 3.2.8) from its list, by `via`: every
/// page of the room, and every other page but those of a ride, is reached
/// there and works without a ride.
fn walk_in_the_room(via: Via) {
    use ocw_client::menu::model::Page;
    let dir = temp(&format!("menu-room-{via:?}"));
    let mut app = app_with(&dir, &["--start-room"]);
    crate::room_list_tests::to_the_list(&mut app);
    let w = menu_walk::walk(&mut app, via);
    println!(
        "start room by {via:?}: {} pages reached, {} lines",
        w.reached.len(),
        w.lines.len()
    );
    let mut fails = Vec::new();
    for f in menu_walk::verdict(&w, Platform::Desktop, via) {
        let page = f.strip_prefix(&format!("Desktop by {via:?}: "));
        let rides =
            |p: &str| p.contains(" not reached") && RIDE_ONLY.iter().any(|r| p.starts_with(r));
        if !page.is_some_and(rides) {
            fails.push(f);
        }
    }
    for p in [
        Page::Room,
        Page::RoomMore,
        Page::Sub(ocw_client::menu::pages::Page::OpenRooms),
        Page::Sub(ocw_client::menu::pages::Page::Worlds),
        Page::Sub(ocw_client::menu::pages::Page::PlacesMore),
        Page::Sub(ocw_client::menu::pages::Page::PlannedRides),
    ] {
        if !w.reached.contains(&p) {
            fails.push(format!("{p:?} not reached by {via:?}"));
        }
    }
    assert!(fails.is_empty(), "{fails:#?}\n{}", w.trace.join("\n"));
    assert!(ocw_ui::room::in_room(app.world()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn menu_walk_in_the_start_room_by_keys() {
    walk_in_the_room(Via::Keys);
}

#[test]
fn menu_walk_in_the_start_room_by_pad() {
    walk_in_the_room(Via::Pad);
}

#[test]
fn menu_walk_in_the_start_room_by_touch() {
    walk_in_the_room(Via::Touch);
}

/// The commands not run without arguments in the walk, and why.
pub(crate) const SKIP: &[(&str, &str)] = &[
    ("signin", "opens the browser for the accounts server"),
    ("strava.connect", "opens the browser for Strava"),
    ("strava.open", "opens Strava in the browser"),
    ("net", "reaches the public game server"),
    ("net.check", "reaches the public game server"),
    ("join.public", "fetches the public server's join info"),
    ("join.go", "connects to a game server"),
    ("join.paste", "reads the system clipboard"),
    ("copy", "writes the system clipboard"),
    ("devices.scan", "a Bluetooth scan (hardware)"),
    ("hr.scan", "a Bluetooth and ANT+ scan (hardware)"),
    ("bridge.share", "opens a port on the network"),
    ("vr", "starts the headset runtime (hardware)"),
];

/// Every console command of the desktop: `--help` prints a usage (its
/// subcommands' too), a run without arguments does not panic. Runs in a
/// child process whose data, config and home folders are temporary (a
/// command without arguments may save a file there).
#[test]
fn console_walk_desktop() {
    console_walk_of("ride");
}

/// Every command in the start room (spec 3.2.8): one that needs a ride
/// says so instead of ending the app.
#[test]
fn console_walk_in_the_start_room() {
    console_walk_of("room");
}

/// Lines with valid arguments for every command that needs some (without
/// them it stops at its usage text and its code is not reached), for the
/// start room: `console_lines_in_the_start_room` fails for a command that is
/// missing here and in [`ROOM_SKIP`].
const ROOM_LINES: &[&str] = &[
    // The way to a ride and back (3.2.8 stage 2).
    "ride.end room",
    "ride.end room --yes",
    "ride.without-trainer",
    "planned.subscribe 5 on",
    "planned.line join",
    // The trainer and the sensors.
    "sim.power 100",
    "sim.power -50",
    "devices.cadence auto",
    "devices.trainer auto",
    "devices.hr auto",
    "devices.autozero none on",
    "devices.calibrate none",
    "devices.forget none",
    "devices.virtual 150",
    "hr.pair none",
    "hr.reconnect off",
    "hr.test 120 130 1",
    "trainer.mode erg",
    "trainer.mode sim",
    "trainer.difficulty 50",
    "erg.target 180",
    // The ride.
    "teleport 1.2",
    "teleport.xz 10 20",
    "rider.steer 1.5",
    "rider.lean 5",
    "rider.autodrive on",
    "rider.wild on",
    "ride.turn +",
    "ride.turn left",
    "ride.chaotic_bots on",
    "ride.collisions on",
    "ride.hit_warning on",
    "ride.proximity_cue on",
    "ride.roundabout_exit random",
    "ride.import-gpx /nowhere/track.gpx",
    "ride.library-route none",
    "steer.dead_zone 1",
    "steer.invert on",
    "steer.sensitivity 1",
    "key.tap ArrowUp",
    "key.hold ArrowUp on",
    "key.hold ArrowUp off",
    "event race",
    "event group --watts 150",
    "event cancel",
    "workout list",
    "workout start --example 1",
    "workout skip",
    "workout pause",
    "workout stop",
    "dev.bot_bike 0 --best",
    "dev.damage frame 50",
    "dev.grip draped",
    "dev.steer 5",
    // The view.
    "air.follow list",
    "air.follow pick",
    "blink on",
    "camera.aim 10 5",
    "camera.closeup face",
    "camera.closeup off",
    "camera.fov 60",
    "camera.look 10 5",
    "camera.mode side",
    "camera.mode chase",
    "camera.orbit 10 5",
    "god.cruise 1 0 0",
    "god.pose 0 0 50 0 0",
    "god.scroll 1 1 0.1",
    "god.pointer 1 1 0.1",
    "god.view first",
    "hud.navi.fields ride power,speed",
    "hud.units imperial",
    "ui.palette standard",
    "ui.scale 1",
    // The sound and the voice.
    "audio.output none",
    "audio.play bell",
    "audio.volume 50",
    "voice.block 1",
    "voice.mute 1",
    "voice.select 1",
    "voice.volume 1 50",
    "voice.echo-test-fake off",
    // The files.
    "files.migrate ask",
    "files.move cancel",
    "history.delete 1",
    "history.export 1",
    "history.photos 1",
    "history.show 1",
    "strava.mark-uploaded none",
    "strava.waiting no",
    "set ride.bots 3",
    // The worlds.
    "host.plan bots +1",
    "world list",
    "world info",
    "world.pick 47.14 9.52",
    "place.card \"Vaduz\" 47.14 9.52",
    "place.with host",
    "place.route none",
    "planned.file 7",
    "planned.wait off",
    // The riders and the workshop.
    "hearts.grant 500",
    "bikes.buy none",
    "bikes.hang 1",
    "bikes.sell none",
    "bikes.select mtb",
    "bikes.select road --now",
    "riders.add \"Bea Climber\" --weight 58",
    "riders.edit \"Bea Climber\" --bike tt",
    "riders.select \"Bea Climber\"",
    "riders.remove \"Bea Climber\"",
    "workshop.buy none",
    "workshop.equip none",
    "workshop.sell none",
    "workshop.unequip saddle",
    "workshop.paint #336699",
    "workshop.damage frame 50",
    "workshop.repair frame",
    "workshop.mirror on",
    "workshop.mirror off",
    "workshop.ride_window off",
    "workshop.page jersey --choose jersey.aero.upper",
    "workshop.page hair --more",
    "workshop.page bike",
    "workshop.undo",
];

/// Lines that lead to a ride: run last, each in a room of its own.
const LEAVING: &[&str] = &[
    "ride.switch --route hills",
    "ride.again",
    "world switch none",
    "host start --port 48931 --upnp off --voice off",
    // (Nobody answers there.)
    "join 127.0.0.1:48932",
];

/// Commands with arguments not run in the start room, and why ([`SKIP`]
/// too).
const ROOM_SKIP: &[(&str, &str)] = &[
    ("devices.connect", "Bluetooth (hardware)"),
    ("exec", "runs a file of commands"),
    ("files.home", "a folder dialog"),
    ("host", "opens a port on the network (LEAVING has it)"),
    ("place.go", "loads a streamed world"),
    ("planned.ask", "fetches the public server's rides"),
    ("planned.join", "fetches the public server's rooms"),
    ("room.ask", "fetches the public server's rooms"),
    ("room.join", "fetches the public server's rooms"),
    (
        "world.list-refresh",
        "fetches the public server's world list",
    ),
    ("world.open", "loads a streamed world"),
];

/// Every command with arguments, and every line a row of the menu runs, in
/// the start room (spec 3.2.8): `devices.cadence` and `sim.power` ended the
/// app there, which a walk without arguments does not find.
#[test]
fn console_lines_in_the_start_room() {
    console_walk_of("room-lines");
}

/// The child of [`console_lines_in_the_start_room`].
fn room_lines(dir: &Path) {
    let make = || {
        let mut app = app_with(dir, &["--start-room"]);
        crate::room_list_tests::to_the_list(&mut app);
        app
    };
    let first = |l: &str| l.split_whitespace().next().unwrap_or_default().to_owned();
    let skipped = |l: &str| {
        let c = first(l);
        ROOM_SKIP.iter().chain(SKIP).any(|(n, _)| *n == c)
    };
    // What needs arguments has a line here.
    let runs = menu_walk::console_walk(&make, SKIP);
    for r in runs.iter().filter(|r| r.needs_args) {
        if !skipped(&r.name) && !ROOM_LINES.iter().any(|l| first(l) == r.name) {
            println!("WALK panic {}: no line in ROOM_LINES", r.name);
        }
    }
    println!("WALK commands {}", runs.len());
    let menu = menu_walk::walk(&mut make(), Via::Touch).lines;
    assert!(menu.len() > 500, "{} lines of the menu", menu.len());
    let lines: Vec<(&str, bool)> = ROOM_LINES
        .iter()
        .map(|l| (*l, true))
        // (LEAVING has the rows that ride.)
        .chain(
            menu.iter()
                .filter(|l| !ocw_client::menu::room::starts_ride(l))
                .map(|l| (l.as_str(), false)),
        )
        .filter(|(l, _)| !skipped(l))
        .collect();
    println!("WALK subcommands {} lines", lines.len());
    let mut app = make();
    for (line, ours) in lines {
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let said = menu_walk::run(&mut app, line, Permission::Admin);
            app.update();
            app.update();
            said
        }));
        match ran {
            Ok(said) if ours && said.iter().any(|l| l.contains("Usage:")) => {
                println!("WALK panic {line}: not valid: {}", said.join(" | "));
            }
            Ok(_) if !ocw_ui::room::in_room(app.world()) => {
                println!("WALK panic {line}: left the room (LEAVING)");
                app = make();
            }
            Ok(_) => {}
            Err(_) => {
                println!("WALK panic {line}");
                app = make();
            }
        }
    }
    for line in LEAVING {
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut app = make();
            let said = menu_walk::run(&mut app, line, Permission::Admin);
            assert!(!said.iter().any(|l| l.contains("Usage:")), "{said:?}");
            for _ in 0..300 {
                app.update();
                std::thread::sleep(Duration::from_millis(5));
            }
            !ocw_ui::room::in_room(app.world())
        }));
        match ran {
            Ok(rides) => println!(
                "WALK skipped {line}: {}",
                if rides { "rides" } else { "in the room" }
            ),
            Err(_) => println!("WALK panic {line}"),
        }
    }
}

fn console_walk_of(place: &str) {
    let dir = temp(&format!("console-{place}"));
    let exe = std::env::current_exe().expect("the test binary");
    let out = std::process::Command::new(exe)
        .args([
            "walk_tests::console_walk_desktop_child",
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("OCW_WALK_CHILD", place)
        .env("OCW_DATA_DIR", dir.join("data"))
        .env("OCW_CONFIG_DIR", dir.join("config"))
        .env("HOME", &dir)
        .env("XDG_DATA_HOME", dir.join("xdg-data"))
        .env("XDG_CONFIG_HOME", dir.join("xdg-config"))
        .env("OCW_OPEN_URL", "true")
        .output()
        .expect("the child runs");
    let text = String::from_utf8_lossy(&out.stdout);
    let _ = std::fs::remove_dir_all(&dir);
    let lines: Vec<&str> = text
        .lines()
        .filter_map(|l| l.find("WALK ").map(|i| &l[i..]))
        .collect();
    let count = lines
        .iter()
        .find_map(|l| l.strip_prefix("WALK commands "))
        .and_then(|n| n.trim().parse::<usize>().ok());
    assert!(
        out.status.success() && count.is_some_and(|n| n > 200),
        "the child: {}\n{}\n{}",
        out.status,
        text,
        String::from_utf8_lossy(&out.stderr)
    );
    for l in lines.iter().filter(|l| {
        ["WALK commands", "WALK subcommands", "WALK skipped"]
            .iter()
            .any(|p| l.starts_with(p))
    }) {
        println!("desktop console: {l}");
    }
    let fails: Vec<&&str> = lines
        .iter()
        .filter(|l| l.starts_with("WALK panic") || l.starts_with("WALK no-help"))
        .collect();
    assert!(fails.is_empty(), "{fails:#?}");
}

/// The child of [`console_walk_desktop`] (only with its environment).
#[test]
#[ignore = "run by console_walk_desktop in a child process with temporary folders"]
fn console_walk_desktop_child() {
    let Ok(place) = std::env::var("OCW_WALK_CHILD") else {
        return;
    };
    let dir = temp("console-child");
    let start: &[&str] = match place.as_str() {
        "room" => &["--start-room"],
        _ => &["--start-choice", "local"],
    };
    if place == "room-lines" {
        return room_lines(&dir);
    }
    let runs = menu_walk::console_walk(&|| app_with(&dir, start), SKIP);
    report(&runs);
}

/// The child's lines for the parent test.
fn report(runs: &[menu_walk::CommandRun]) {
    let subs: usize = runs.iter().map(|r| r.subcommands.len()).sum();
    let skipped = runs.iter().filter(|r| r.skipped.is_some()).count();
    println!("WALK commands {}", runs.len());
    println!("WALK subcommands {subs}");
    println!("WALK skipped {skipped}");
    for r in runs {
        if let Some(p) = &r.panic {
            println!("WALK panic {}: {}", r.name, p.replace('\n', " | "));
        }
        for n in &r.no_help {
            println!("WALK no-help {n}");
        }
        if let Some(why) = r.skipped {
            println!("WALK skip {}: {why}", r.name);
        }
    }
}
