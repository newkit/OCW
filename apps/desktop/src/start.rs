//! Where the desktop app starts (spec 3.2.8): **in the start room**, unless
//! the command line decides ([`decided_by`]): a world or route, a server, a
//! join link, a workout, screenshots and captures, scripted commands, VR, the
//! kiosk / show mode. Such a start rides at once, as ever – without a world
//! on the built-in test route – so kiosks, scripts and tests never stop at a
//! list.
//!
//! The question of 3.2.4 (*Connect to a server* / *Ride locally*) is gone:
//! the room's list has both. `--start-choice` still decides explicitly:
//! `local` rides the built-in route at once, `ask` starts in the room,
//! `server` there with *Join with a link* open, `public` there joining the
//! public server. `--start-room` starts in the room although a script drives
//! the app (its own pictures and tests).

use bevy::prelude::*;
use ocw_client::menu::model::Action;
use ocw_client::menu::pages::Page as SubPage;
use ocw_render::RideView;
use ocw_ui::menu::MenuState;
use ocw_world::Route;

use crate::Args;
use crate::ride::retired::AtStart;
use crate::ride::setup::RideSetup;

/// The option that decides the start, if one does (`None`: the room).
pub fn decided_by(args: &Args) -> Option<&'static str> {
    names_a_ride(args).or_else(|| scripted(args))
}

/// The option that names a ride, or has the app do something else than ride
/// (spec 3.2.8 Q2 (b): a given world or route rides at once). It wins over
/// `--start-room`.
fn names_a_ride(args: &Args) -> Option<&'static str> {
    let flags = [
        (args.server.is_some(), "--server"),
        (args.join.is_some(), "--join"),
        (args.world.is_some(), "--world"),
        (args.route.is_some(), "--route"),
        (args.route_file.is_some(), "--route-file"),
        (args.route_gpx.is_some(), "--route-gpx"),
        (args.free_ride, "--free-ride"),
        (args.start.is_some(), "--start"),
        (args.start_at.is_some(), "--start-at"),
        (args.workout.is_some(), "--workout"),
        // A ride in the headset (or `vr.enabled`): VR has no room (the
        // first WiVRn run on leela, 2026-12-16, spec 14 Phase 11, 11K).
        (args.vr, "--vr"),
        (args.vr_sim, "--vr-sim"),
        (args.portrait.is_some(), "--portrait"),
        // The kiosk's show mode (scripts/kiosk-show.args).
        (args.no_hearts, "--no-hearts"),
        (args.fetch_world.is_some(), "--fetch-world"),
        (args.keep_region.is_some(), "--keep-region"),
        (args.list_worlds, "--list-worlds"),
    ];
    first(&flags)
}

/// The option of a script that drives the app itself.
fn scripted(args: &Args) -> Option<&'static str> {
    let flags = [
        (args.screenshot.is_some(), "--screenshot"),
        (args.capture.is_some(), "--capture"),
        (!args.commands.is_empty(), "--cmd"),
        (!args.exec.is_empty(), "--exec"),
        (!args.timed.is_empty(), "--at"),
        (args.relaunch_test.is_some(), "--relaunch-test"),
    ];
    first(&flags)
}

fn first(flags: &[(bool, &'static str)]) -> Option<&'static str> {
    flags.iter().find(|(on, _)| *on).map(|(_, name)| *name)
}

/// Where the app starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartMode {
    /// In a ride.
    Ride,
    /// In the start room, without a ride (spec 3.2.8).
    Room,
}

/// See the module's documentation.
pub fn start_mode(args: &Args) -> StartMode {
    if names_a_ride(args).is_some() {
        return StartMode::Ride;
    }
    if args.start_room {
        return StartMode::Room;
    }
    match args.start_choice.as_deref() {
        Some("local") => StartMode::Ride,
        Some(_) => StartMode::Room,
        None if decided_by(args).is_some() => StartMode::Ride,
        None => StartMode::Room,
    }
}

/// What opens at the start (`--start-choice server|public`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opens {
    Join,
    Public,
}

fn opens(args: &Args) -> Option<Opens> {
    match args.start_choice.as_deref() {
        Some("server") => Some(Opens::Join),
        Some("public") => Some(Opens::Public),
        _ => None,
    }
}

/// Sets the app's start up in `world`, before its plugins: the ride
/// loaded (`Some`), or the start room (`None`). Returns the route of the
/// first session (in the room a placeholder nobody rides).
pub fn insert_start(world: &mut World, setup: Option<RideSetup>) -> Route {
    let Some(setup) = setup else {
        ocw_ui::room::start_in_room(world);
        let rider = crate::settings::local_rider(world).name;
        world.insert_resource(crate::ride::RoomRider(rider));
        return world.resource::<RideView>().route.clone();
    };
    let (route, terrain_base) = (setup.route.clone(), setup.terrain_base.clone());
    crate::ride::insert_setup(world, setup);
    let free_ride = world.contains_resource::<crate::connection::FreeRideSetup>();
    world.insert_resource(RideView {
        terrain_base,
        free_ride,
        ..RideView::new(route.clone())
    });
    route
}

/// What becomes of the ride the command line named in a map that is gone
/// ([`crate::ride::retired::at_the_start`]): said in the room, or over the
/// ride a script starts instead; or asked for once the app runs.
#[derive(Resource, Default)]
pub struct NotStarted(pub Option<AtStart>);

fn not_started(world: &mut World) {
    let left = world
        .get_resource_mut::<NotStarted>()
        .and_then(|mut n| n.0.take());
    match left {
        None => {}
        Some(AtStart::Gone(why)) => say_not_started(world, &why),
        Some(AtStart::Ask(line)) => world
            .resource_mut::<ocw_render::console::ConsoleState>()
            .queue(line),
    }
}

/// Why a ride did not start: a page of the room, or over the ride that
/// goes on.
pub(crate) fn say_not_started(world: &mut World, why: &str) {
    if ocw_ui::room::in_room(world) {
        ocw_ui::room::failed(world, why);
    } else {
        ocw_ui::world_list::say(world, format!("This ride did not start: {why}"));
    }
}

/// Opens what `--start-choice` asks for.
pub struct StartPlugin;

impl Plugin for StartPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, (open_at_start, not_started).chain());
    }
}

fn open_at_start(world: &mut World) {
    let args = world.resource::<Args>();
    match (start_mode(args), decided_by(args)) {
        (StartMode::Room, _) => info!("start: in the room"),
        (StartMode::Ride, by) => info!(
            "start: riding at once ({})",
            by.unwrap_or("--start-choice local")
        ),
    }
    let Some(o) = opens(args) else { return };
    world
        .resource_mut::<MenuState>()
        .queue(Action::OpenSub(SubPage::Join));
    if o == Opens::Public {
        world
            .resource_mut::<ocw_render::console::ConsoleState>()
            .queue("join public");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{CommandFactory, Parser};

    fn args(v: &[&str]) -> Args {
        Args::parse_from(std::iter::once("ocw-desktop").chain(v.iter().copied()))
    }

    /// The options that name a ride.
    const RIDES: [&[&str]; 18] = [
        &["--world", "w.ocwpkg"],
        &[
            "--world",
            "https://worlds.example.org/grid/latest/root.json",
        ],
        &["--route", "loop"],
        &["--route-file", "r.toml"],
        &["--world", "w.ocwpkg", "--route-gpx", "r.gpx"],
        &["--free-ride", "--world", "w.ocwpkg"],
        &["--start", "1,2"],
        &[
            "--keep-region",
            "https://worlds.example.org/grid/latest/root.json",
        ],
        &["--start-at", "47.1,9.5"],
        &["--server", "127.0.0.1:47800"],
        &["--join", "ocw://127.0.0.1:47800"],
        &["--join", "public"],
        // What a browser's link button hands over.
        &["ocw://127.0.0.1:47800"],
        &["--workout", "w.zwo"],
        &["--vr"],
        &["--vr-sim"],
        &["--portrait", "p.png"],
        // The kiosk's show mode (scripts/kiosk-show.args).
        &["--virtual", "--power", "500", "--no-hearts"],
    ];
    /// The options of scripts that drive the app.
    const SCRIPTED: [&[&str]; 6] = [
        &["--screenshot", "s.jpg"],
        &["--capture", "frames"],
        &["--cmd", "hud on"],
        &["--exec", "scene.cfg"],
        &["--at", "2=hud on"],
        &["--relaunch-test", "reset,exit:7"],
    ];

    fn parsed(v: &[&str]) -> Args {
        let mut a = args(v);
        a.adopt_link();
        a
    }

    #[test]
    fn a_plain_start_opens_in_the_room_and_a_named_ride_rides_at_once() {
        assert_eq!(start_mode(&args(&[])), StartMode::Room);
        // Settings that do not say where to ride.
        for plain in [
            &["--fullscreen", "--name", "Ada Rider", "--bots", "3"][..],
            &["--virtual", "--power", "200"],
            &["--rider", "Bea Climber"],
        ] {
            assert_eq!(start_mode(&args(plain)), StartMode::Room, "{plain:?}");
        }
        for deciding in RIDES.iter().chain(&SCRIPTED) {
            let a = parsed(deciding);
            assert!(decided_by(&a).is_some(), "{deciding:?}");
            assert_eq!(start_mode(&a), StartMode::Ride, "{deciding:?}");
            assert_eq!(opens(&a), None, "{deciding:?}");
        }
        let a = args(&["--join", "public"]);
        assert_eq!(
            crate::ride::join::startup_line(a.join.as_deref().unwrap()),
            "join \"public\""
        );
    }

    #[test]
    fn the_start_choice_decides_explicitly() {
        for (choice, mode, open) in [
            ("ask", StartMode::Room, None),
            ("server", StartMode::Room, Some(Opens::Join)),
            ("public", StartMode::Room, Some(Opens::Public)),
            ("local", StartMode::Ride, None),
        ] {
            let a = args(&["--start-choice", choice]);
            assert_eq!((start_mode(&a), opens(&a)), (mode, open), "{choice}");
            // Also for a script.
            let a = args(&["--start-choice", choice, "--screenshot", "s.jpg"]);
            assert_eq!((start_mode(&a), opens(&a)), (mode, open), "{choice}");
            // A named ride is ridden, whatever opens over it.
            let a = args(&["--start-choice", choice, "--route", "loop"]);
            assert_eq!((start_mode(&a), opens(&a)), (StartMode::Ride, open));
        }
        assert!(Args::try_parse_from(["ocw-desktop", "--start-choice", "later"]).is_err());
    }

    /// `--start-room`: a script in the room; an option that names a ride
    /// still rides at once.
    #[test]
    fn a_script_may_ask_for_the_room_and_a_named_ride_wins() {
        for scripted in SCRIPTED.iter().chain(&[&["--virtual"][..]]) {
            let a: Vec<&str> = ["--start-room"].iter().chain(*scripted).copied().collect();
            assert_eq!(start_mode(&args(&a)), StartMode::Room, "{scripted:?}");
        }
        for ride in RIDES {
            let a: Vec<&str> = ["--start-room"].iter().chain(ride).copied().collect();
            assert_eq!(start_mode(&parsed(&a)), StartMode::Ride, "{ride:?}");
        }
        let help = Args::command().render_long_help().to_string();
        assert!(!help.contains("--start-room"), "hidden from riders");
    }

    fn repo() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    /// The commands of a script (continued lines joined) that start this
    /// app itself, not through `drive.sh`.
    fn launches(text: &str) -> Vec<String> {
        let text = text.replace("\\\n", " ").replace("`\n", " ");
        let own = [
            "\"$app\"",
            "\"$APP\"",
            "$app",
            "$APP",
            "\"$OCW_APP\"",
            "\"$DESKTOP\"",
            "\"\\$DESKTOP\"",
            "/ocw-desktop",
            "/ocw-desktop\"",
            "ocw-desktop",
        ];
        text.lines()
            .filter(|l| !l.trim_start().starts_with(['#', '*']))
            // `cargo build -p ocw-desktop --features …` builds it.
            .filter(|l| !l.contains("cargo build") && !l.contains("build --release"))
            .filter(|l| {
                let words: Vec<&str> = l.split_whitespace().collect();
                words.windows(2).any(|w| {
                    let program = own.contains(&w[0]) || w[0].ends_with("/ocw-desktop");
                    program && (w[1].starts_with("--") && w[1] != "--help" && w[1] != "--version")
                })
            })
            .map(str::to_owned)
            .collect()
    }

    /// The scripts, kiosk files and Makefile targets of ours start as they
    /// did before the room (spec 3.2.8 stage 3): each start of the app found
    /// ([`launches`]) has an option that decides. (`make run` is a rider's
    /// start; a start under another name – `"$bin"`, a Python list, a
    /// PowerShell call – is not seen here.)
    #[test]
    fn every_script_starts_as_before() {
        // `cargo run -p ocw-desktop` and packages, not starts of a script;
        // the room's own pictures and times.
        const NOT: [&str; 2] = ["start-room-shots.sh", "start-room-times.py"];
        let deciding: Vec<String> = Args::command()
            .get_arguments()
            .filter_map(|a| a.get_long().map(|l| format!("--{l}")))
            .filter(|l| {
                RIDES.iter().chain(&SCRIPTED).any(|o| {
                    o.contains(&l.as_str()) && !["--virtual", "--power"].contains(&l.as_str())
                })
            })
            .collect();
        assert!(deciding.len() > 15, "{deciding:?}");
        fn walk(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if let Ok(text) = std::fs::read_to_string(&p) {
                    out.push((e.file_name().to_string_lossy().into_owned(), text));
                }
            }
        }
        let mut files = Vec::new();
        walk(&repo().join("scripts"), &mut files);
        walk(&repo().join(".claude/skills"), &mut files);
        let make = std::fs::read_to_string(repo().join("Makefile")).unwrap();
        files.push(("Makefile".into(), make));
        assert!(files.len() > 50, "{} files", files.len());
        let mut seen = 0;
        for (name, text) in &files {
            if NOT.contains(&name.as_str()) {
                continue;
            }
            assert!(!text.contains("--start-room"), "{name}");
            for l in launches(text) {
                seen += 1;
                assert!(
                    deciding.iter().any(|d| l.contains(&format!("{d} ")))
                        // The script's own options hold one.
                        || l.contains("VIDEO_APP_ARGS")
                        || l.contains("APP_ARGS"),
                    "{name} starts in the room: {l}"
                );
            }
        }
        assert!(seen >= 3, "{seen} starts found");
        // The driver of nearly all pictures and videos.
        let drive = files.iter().find(|f| f.0 == "drive.sh").expect("drive.sh");
        assert!(drive.1.contains("--screenshot") && drive.1.contains("--capture"));
        // The restart test starts plain, with its steps.
        for name in ["test-relaunch.py", "test-relaunch.ps1"] {
            let f = files.iter().find(|f| f.0 == name).expect("the script");
            assert!(f.1.contains("--relaunch-test"), "{name}");
        }
        // The kiosks: their arguments, and what the supervisor adds.
        for file in ["kiosk.args", "kiosk-show.args"] {
            let text = std::fs::read_to_string(repo().join("scripts").join(file)).unwrap();
            let words = crate::argsfile::split(&text).unwrap();
            let argv = std::iter::once("ocw-desktop".to_string()).chain(words);
            let a = Args::parse_from(argv);
            assert_eq!(start_mode(&a), StartMode::Ride, "{file}");
        }
    }
}
