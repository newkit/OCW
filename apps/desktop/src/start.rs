//! The start choice of the desktop app (spec 3.2.4 Q3, Q5): at every start
//! that the command line does not decide, the menu opens on *Ride on the
//! public server* (spec 11.5, when `net.public_server` names one) /
//! *Connect to a server* / *Ride locally* with the last choice focused, so
//! Enter takes it (before any choice: *Ride locally* – a solo ride stays
//! local). *Ride on the public server* runs `join public` and opens Ride →
//! Join, which shows how far it is. *Connect to a server* opens Ride → Join (the address field and the
//! recent servers of `ocw.toml [servers]`); *Ride locally* closes the menu
//! and rides on with the local rider in Training mode (every bike and all
//! gear, no hearts; Campaign mode is postponed, see
//! [`ocw_client::menu::start::LocalMode`]). The choice is kept in
//! `ocw.toml [start] choice`.
//!
//! Never asked when an option already decides ([`decided_by`]): a server,
//! a join link, a world or route, screenshots and captures, scripted
//! commands, the kiosk / show mode – so kiosks and tests never stop at the
//! question. `--start-choice ask|local|server` decides explicitly.

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::menu::model::Action;
use ocw_client::menu::pages::Page as SubPage;
use ocw_client::menu::start::{Choice, LocalMode};
use ocw_render::RideView;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_ui::menu::MenuState;
use ocw_world::Route;

use crate::Args;
use crate::config::{self, ConfigFiles};
use crate::ride::setup::RideSetup;

/// The option that decides the start, if one does (`None`: ask).
pub fn decided_by(args: &Args) -> Option<&'static str> {
    let flags: [(bool, &'static str); 20] = [
        (args.server.is_some(), "--server"),
        // A ride in the headset (or `vr.enabled`): the question would wait
        // on a panel the rider may not see yet – ride locally (the first
        // WiVRn run on leela, 2026-12-16, spec 14 Phase 11, 11K).
        (args.vr, "--vr"),
        (args.join.is_some(), "--join"),
        (args.world.is_some(), "--world"),
        (args.route.is_some(), "--route"),
        (args.route_file.is_some(), "--route-file"),
        (args.route_gpx.is_some(), "--route-gpx"),
        (args.free_ride, "--free-ride"),
        (args.start.is_some(), "--start"),
        (args.start_at.is_some(), "--start-at"),
        (args.workout.is_some(), "--workout"),
        (args.screenshot.is_some(), "--screenshot"),
        (args.capture.is_some(), "--capture"),
        (args.portrait.is_some(), "--portrait"),
        // The kiosk's show mode (scripts/kiosk-show.args).
        (args.no_hearts, "--no-hearts"),
        (args.fetch_world.is_some(), "--fetch-world"),
        (args.list_worlds, "--list-worlds"),
        // Scripted runs drive the app themselves.
        (!args.commands.is_empty(), "--cmd"),
        (!args.exec.is_empty(), "--exec"),
        (!args.timed.is_empty(), "--at"),
    ];
    flags.into_iter().find(|(on, _)| *on).map(|(_, name)| name)
}

/// What the start does: ask, or one choice right away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartMode {
    Ask,
    Go(Choice),
    /// `--start-room`: in the start room, without a ride (spec 3.2.8).
    Room,
}

/// Whether the options name a ride (or have the app do something else
/// than ride): then `--start-room` does nothing (spec 3.2.8 Q2 (b): a given
/// world or route rides at once). Scripted options (`--cmd`,
/// `--screenshot`, …) name none: they work in the room too. A start choice
/// given on the command line counts as one, `ask` too.
fn names_a_ride(args: &Args) -> bool {
    args.start_choice.is_some()
        || args.server.is_some()
        || args.join.is_some()
        || args.world.is_some()
        || args.route.is_some()
        || args.route_file.is_some()
        || args.route_gpx.is_some()
        || args.free_ride
        || args.start.is_some()
        || args.start_at.is_some()
        || args.workout.is_some()
        || args.vr
        || args.vr_sim
        || args.portrait.is_some()
        || args.no_hearts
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

/// `--start-choice`, else ask unless an option decides (then local, as
/// before).
pub fn start_mode(args: &Args) -> StartMode {
    if args.start_room && !names_a_ride(args) {
        return StartMode::Room;
    }
    match args.start_choice.as_deref() {
        Some("ask") => StartMode::Ask,
        Some(c) => StartMode::Go(Choice::parse(c).unwrap_or_default()),
        None if decided_by(args).is_some() => StartMode::Go(Choice::Local),
        None => StartMode::Ask,
    }
}

/// The last choice and where it is kept.
#[derive(Resource, Debug, Clone)]
pub struct StartChoice {
    pub last: Choice,
    pub files: Option<ConfigFiles>,
    /// The mode of *Ride locally* (Training mode; Campaign mode later).
    pub local_mode: LocalMode,
}

impl StartChoice {
    fn choose(&mut self, c: Choice) -> Result<(), String> {
        self.last = c;
        match &self.files {
            Some(f) => config::save_start_choice(f, c),
            None => Ok(()),
        }
    }
}

/// The start choice: the page's rows come from `ocw_client::menu::start`
/// (the desktop's menu hooks), this plugin opens it and runs its lines.
#[derive(Default)]
pub struct StartPlugin {
    /// Overrides [`start_mode`] (tests).
    pub mode: Option<StartMode>,
}

impl Plugin for StartPlugin {
    fn build(&self, app: &mut App) {
        let files = app.world().get_resource::<ConfigFiles>().cloned();
        let last = files
            .as_ref()
            .and_then(config::load_start_choice)
            .unwrap_or_default();
        let mode = self.mode.unwrap_or_else(|| {
            app.world()
                .get_resource::<Args>()
                .map_or(StartMode::Go(Choice::Local), start_mode)
        });
        app.insert_resource(StartChoice {
            last,
            files,
            local_mode: LocalMode::Training,
        })
        .insert_resource(OpenAtStart(mode))
        .add_systems(Startup, open_at_start);
        app.console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("start.choose")
                .about("The start choice: connect to a server (Ride -> Join) or ride locally (Training mode); kept for the next start")
                .arg(
                    Arg::new("choice")
                        .required(true)
                        .value_parser(["public", "server", "local"]),
                ),
            |world, m| {
                let c = Choice::parse(m.get_one::<String>("choice").expect("required"))
                    .expect("checked");
                let mut s = world.resource_mut::<StartChoice>();
                let saved = s.choose(c);
                let mode = s.local_mode;
                let mut out = match c {
                    Choice::Public => {
                        let hooks = *world.resource::<ocw_ui::join::JoinHooks>();
                        (hooks.public)(world, false)?
                    }
                    Choice::Server => {
                        "Connect to a server: type its address (Enter), paste a link, or pick a recent server".to_string()
                    }
                    Choice::Local => format!(
                        "riding locally as {} ({}: every bike and all gear, no hearts)",
                        crate::settings::local_rider(world).name,
                        mode.name()
                    ),
                };
                if let Err(e) = saved {
                    out.push_str(&format!(" (choice not saved: {e})"));
                }
                Ok(out)
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("start.ask")
                .about("Show the start choice (Connect to a server / Ride locally) again"),
            |world, _| {
                open(world);
                Ok(String::new())
            },
        ));
    }
}

#[derive(Resource)]
struct OpenAtStart(StartMode);

/// Opens the page with the last choice focused (Enter takes it).
fn open(world: &mut World) {
    let public = crate::ride::public::url(world).is_some();
    let last = match world.resource::<StartChoice>().last {
        Choice::Public if !public => Choice::Server,
        c => c,
    };
    let row = last.row(public);
    let mut m = world.resource_mut::<MenuState>();
    m.queue(Action::OpenSub(SubPage::Start));
    m.queue(Action::Hover(row));
}

fn open_at_start(world: &mut World) {
    match world.resource::<OpenAtStart>().0 {
        StartMode::Ask => {
            info!("start choice: asking (connect to a server or ride locally)");
            open(world);
        }
        StartMode::Go(Choice::Server) => {
            world
                .resource_mut::<MenuState>()
                .queue(Action::OpenSub(SubPage::Join));
        }
        StartMode::Go(Choice::Public) => {
            world
                .resource_mut::<MenuState>()
                .queue(Action::OpenSub(SubPage::Join));
            world
                .resource_mut::<ocw_render::console::ConsoleState>()
                .queue("join public");
        }
        // The start room opens by itself (`ocw_ui::room`).
        StartMode::Go(Choice::Local) | StartMode::Room => {}
    }
}

/// The rows of the page (for the desktop's menu hooks).
pub fn rows(world: &World) -> Vec<ocw_client::menu::pages::Row> {
    let last = world
        .get_resource::<StartChoice>()
        .map(|s| s.last)
        .unwrap_or_default();
    ocw_client::menu::start::rows(
        last,
        &crate::settings::local_rider(world).name,
        crate::ride::public::url(world).as_deref(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn args(v: &[&str]) -> Args {
        Args::parse_from(std::iter::once("ocw-desktop").chain(v.iter().copied()))
    }

    #[test]
    fn a_plain_start_asks_and_deciding_options_skip_the_question() {
        assert_eq!(start_mode(&args(&[])), StartMode::Ask);
        // Settings that do not decide where to ride still ask.
        assert_eq!(
            start_mode(&args(&[
                "--fullscreen",
                "--name",
                "Ada Rider",
                "--bots",
                "3"
            ])),
            StartMode::Ask
        );
        for deciding in [
            &["--server", "127.0.0.1:47800"][..],
            &["--world", "w.ocwpkg"],
            &["--route", "loop"],
            &["--screenshot", "s.jpg"],
            &["--capture", "frames"],
            // The kiosk's show mode (scripts/kiosk-show.args).
            &["--virtual", "--power", "500", "--no-hearts"],
            &["--cmd", "hud on"],
            &["--at", "2=hud on"],
            &["--join", "ocw://127.0.0.1:47800"],
            &["--vr"],
        ] {
            let a = args(deciding);
            assert!(decided_by(&a).is_some(), "{deciding:?}");
            assert_eq!(start_mode(&a), StartMode::Go(Choice::Local), "{deciding:?}");
        }
        // Explicitly.
        assert_eq!(
            start_mode(&args(&["--start-choice", "ask", "--screenshot", "s.jpg"])),
            StartMode::Ask
        );
        assert_eq!(
            start_mode(&args(&["--start-choice", "server"])),
            StartMode::Go(Choice::Server)
        );
        assert_eq!(
            start_mode(&args(&["--start-choice", "public"])),
            StartMode::Go(Choice::Public)
        );
        // A plain start never goes online by itself (the start choice
        // asks; riding locally is the choice marked before any other).
        assert_eq!(Choice::default(), Choice::Local);
        // `--join public` decides: the public server, no question.
        let a = args(&["--join", "public"]);
        assert_eq!(decided_by(&a), Some("--join"));
        assert_eq!(
            crate::ride::join::startup_line(a.join.as_deref().unwrap()),
            "join \"public\""
        );
        assert!(Args::try_parse_from(["ocw-desktop", "--start-choice", "later"]).is_err());
    }

    /// The kiosk's default arguments never stop at the question.
    #[test]
    fn the_kiosk_show_arguments_decide() {
        let text = include_str!("../../../scripts/kiosk-show.args");
        let words = crate::argsfile::split(text).unwrap();
        let argv: Vec<String> = std::iter::once("ocw-desktop".to_string())
            .chain(words)
            .collect();
        let a = Args::parse_from(argv);
        assert_ne!(start_mode(&a), StartMode::Ask);
        assert_eq!(start_mode(&a), StartMode::Go(Choice::Local));
    }

    /// Spec 3.2.8 stage 1: the start room is only there on request, and an
    /// option that names a ride still rides at once.
    #[test]
    fn the_start_room_needs_its_option_and_a_named_ride_wins() {
        assert_eq!(start_mode(&args(&["--start-room"])), StartMode::Room);
        // Scripts and pictures of the room.
        for scripted in [
            &["--screenshot", "s.jpg"][..],
            &["--capture", "frames"],
            &["--cmd", "fps on"],
            &["--at", "2=fps on"],
            &["--virtual", "--power", "200"],
        ] {
            let a: Vec<&str> = ["--start-room"].iter().chain(scripted).copied().collect();
            assert_eq!(start_mode(&args(&a)), StartMode::Room, "{scripted:?}");
        }
        for ride in [
            &["--world", "w.ocwpkg"][..],
            &["--route", "loop"],
            &["--server", "127.0.0.1:47800"],
            &["--join", "ocw://127.0.0.1:47800"],
            &["--vr"],
            &["--no-hearts"],
            &["--start-choice", "ask"],
            &["--start-choice", "public"],
            &["--start-choice", "server"],
            &["--start-choice", "local"],
        ] {
            let a: Vec<&str> = ["--start-room"].iter().chain(ride).copied().collect();
            assert_eq!(start_mode(&args(&a)), start_mode(&args(ride)), "{ride:?}");
            assert_ne!(start_mode(&args(&a)), StartMode::Room, "{ride:?}");
        }
        let help = <Args as clap::CommandFactory>::command()
            .render_long_help()
            .to_string();
        assert!(!help.contains("--start-room"), "hidden from riders");
    }

    /// No script, kiosk file or Makefile target starts in the room: what
    /// they start is as before.
    #[test]
    fn no_script_starts_in_the_room() {
        fn walk(dir: &std::path::Path, seen: &mut usize) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, seen);
                } else if p.ends_with("scripts/start-room-shots.sh") {
                    // The room's own pictures.
                } else if let Ok(text) = std::fs::read_to_string(&p) {
                    *seen += 1;
                    assert!(!text.contains("--start-room"), "{}", p.display());
                }
            }
        }
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut seen = 0;
        walk(&repo.join("scripts"), &mut seen);
        walk(&repo.join(".claude/skills"), &mut seen);
        assert!(seen > 50, "{seen} files");
        let make = std::fs::read_to_string(repo.join("Makefile")).unwrap();
        assert!(!make.contains("--start-room"));
        for file in ["kiosk.args", "kiosk-show.args"] {
            let text = std::fs::read_to_string(repo.join("scripts").join(file)).unwrap();
            let words = crate::argsfile::split(&text).unwrap();
            let argv = std::iter::once("ocw-desktop".to_string()).chain(words);
            let a = Args::parse_from(argv);
            assert_ne!(start_mode(&a), StartMode::Room, "{file}");
        }
    }
}
