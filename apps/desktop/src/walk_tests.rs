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
    let capture = dir.join("capture");
    let cache = dir.join("no-cache");
    let mut argv = vec![
        "ocw-desktop",
        "--bots",
        "0",
        "--virtual",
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
        crate::start::StartPlugin { mode: Some(mode) },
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

/// The same walk by keys in the start room (spec 3.2.8): every page the
/// menu reaches there works without a ride.
#[test]
fn menu_walk_in_the_start_room() {
    let dir = temp("menu-room");
    let mut app = app_with(&dir, &["--start-room"]);
    let w = menu_walk::walk(&mut app, Via::Keys);
    println!(
        "start room: {} pages reached, {} lines",
        w.reached.len(),
        w.lines.len()
    );
    assert!(ocw_ui::room::in_room(app.world()));
    let _ = std::fs::remove_dir_all(&dir);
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
