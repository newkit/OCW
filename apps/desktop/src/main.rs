//! Open Cycling World desktop client.
//!
//! Wires the pieces together (spec §6.1):
//! - a device backend (Phase 1: the virtual trainer) on its own thread,
//! - the in-process local server on its own thread at 50 Hz (or a remote
//!   server over QUIC with `--server`),
//! - client-side prediction of the local rider and interpolation of others,
//! - the Bevy renderer from `ocw-render`.

mod account;
mod activities;
mod ant_access;
mod argsfile;
mod audio;
mod automation;
mod bridge;
mod build_id;
mod camera_path;
mod collisions;
mod config;
mod connection;
mod devices;
mod diagnostics;
mod ghost;
mod god;
mod graphics_memory;
mod home;
mod icon;
mod input;
#[cfg(test)]
mod input_effect;
mod known_devices;
mod logfile;
mod menu;
mod monitor;
mod netcheck;
mod photo_wall;
mod photos;
mod reconnect;
mod recording;
mod ride_file;
// World → Regions' downloader (spec 4.7.4 R-2).
#[cfg(test)]
mod first_sight_tests;
#[cfg(test)]
mod open_rooms_tests;
#[cfg(test)]
mod planned_rides_tests;
#[cfg(test)]
mod planned_wait_tests;
mod regions;
mod restart;
mod ride;
#[cfg(test)]
mod ride_line_tests;
mod riders_page;
#[cfg(test)]
mod room_list_tests;
#[cfg(test)]
mod room_tests;
mod settings;
mod start;
mod strava;
mod surface;
#[cfg(test)]
mod there_and_back_tests;
mod timemachine;
mod video;
mod voice;
mod vr;
#[cfg(test)]
mod walk_tests;
mod weather;
#[cfg(test)]
mod where_to_ride_tests;
mod winconsole;
mod workout;
mod workshop;
mod world_stream;
mod worlds;

// Shared with the browser app (spec §14 Phase 10): `crate::client`,
// `crate::event` keep working for the modules here.
use ocw_client::{client, event, trainer};

use std::path::PathBuf;

use bevy::prelude::*;
use bevy::window::{MonitorSelection, PresentMode, WindowMode, WindowResolution};
use clap::{CommandFactory, FromArgMatches, Parser};
use ocw_core::SIM_TICK_HZ;
use ocw_render::OcwRenderPlugins;
use ocw_render::console::{ConsoleState, Permission};
use ocw_render::hud::VersionLabel;
use ocw_world::Route;

impl Args {
    /// A route on the road graph: `--route-gpx`, or `--route NAME` (not a
    /// test route) with `--world`.
    pub fn graph_route(&self) -> bool {
        self.world.is_some()
            && (self.route_gpx.is_some()
                || self
                    .route
                    .as_deref()
                    .is_some_and(|r| ride::setup::test_route(r).is_none()))
    }

    /// The `--route` given, else the default test route (hills).
    pub fn route_name(&self) -> &str {
        self.route.as_deref().unwrap_or(DEFAULT_TEST_ROUTE)
    }

    /// `--world` without anything to ride in it (no --route, --route-file,
    /// --route-gpx or --free-ride) and without a place: the package's first
    /// route, or a free ride ([`ride::setup::build`]).
    pub fn world_alone(&self) -> bool {
        self.no_ride_named() && !self.names_a_place()
    }

    /// `--world` with a place and nothing to ride there: a free ride at
    /// that place (spec 3.2.1 *A place alone is a free ride there*).
    pub fn place_alone(&self) -> bool {
        self.no_ride_named() && self.names_a_place()
    }

    fn no_ride_named(&self) -> bool {
        self.world.is_some()
            && self.route.is_none()
            && self.route_file.is_none()
            && self.route_gpx.is_none()
            && !self.free_ride
    }

    /// `--start`, `--start-at` or an earth's `#LAT,LON`.
    fn names_a_place(&self) -> bool {
        let earth = || ocw_worldstore::stream::grid::source_of(self.world.as_deref()?)?.start;
        self.start.is_some() || self.start_at.is_some() || earth().is_some()
    }
}

/// The test route ridden without `--route` (and without `--world`).
pub const DEFAULT_TEST_ROUTE: &str = "hills";

/// `--workshop-as`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum WorkshopAs {
    Wallet,
    SignedOut,
    Offline,
}

#[derive(Parser, Debug, Clone, Resource)]
// A later occurrence of an option replaces an earlier one, so the command
// line overrides the defaults file (argsfile.rs); repeatable options append.
#[command(
    version = build_id(),
    about = "Open Cycling World desktop client",
    args_override_self = true
)]
pub struct Args {
    /// Display name of the local rider (default: the rider profile's).
    #[arg(long, default_value = "Rider")]
    pub name: String,
    /// Initial power of the virtual trainer in watts.
    #[arg(long, default_value_t = 200.0)]
    pub power: f64,
    /// Number of test riders on the local server.
    #[arg(long, default_value_t = 10)]
    pub bots: u32,
    /// Ride on a remote game server (`ocw-server --listen`) over QUIC
    /// instead of the in-process local server: HOST[:PORT] (default port
    /// 47800). Ride the same course as the server (--route / --world).
    #[arg(long, value_name = "ADDR", conflicts_with = "capture")]
    pub server: Option<String>,
    /// Join a shared ride by its link (spec §6.2 *Join links*;
    /// `ocw://HOST[:PORT]?cert=SHA256&world=…&route=…`, as ocw-server and
    /// Ride -> Host a ride print it): the app starts alone and switches to
    /// the server's ride once its world is loaded (Ride -> Join).
    /// `--join public`: the public server (spec 11.5, 11.6 Q1;
    /// the deploy server ocw.newk.it, setting net.public_server): its join info is
    /// fetched and its world checked first.
    #[arg(long, value_name = "LINK", conflicts_with_all = ["server", "capture"])]
    pub join: Option<String>,
    /// Check a server without joining and exit (spec 6.2 *Connection
    /// check*): its join info, the UDP/QUIC and WebTransport handshakes,
    /// the voice server. HOST: a host (its https://HOST/join.json), a join
    /// info URL or a join link; without it the public server (or --join's
    /// link). Exit code 0 when everything answered.
    #[arg(long, value_name = "HOST", num_args = 0..=1, default_missing_value = "")]
    pub check_server: Option<String>,
    /// SHA-256 fingerprint of the server's certificate (ocw-server prints
    /// it at start); the connection is refused if it does not match.
    #[arg(long, value_name = "SHA256", requires = "server")]
    pub server_cert: Option<String>,
    /// Development only: accept any server certificate. Refused unless the
    /// server is on this machine (127.0.0.1 / ::1).
    #[arg(long, requires = "server", conflicts_with = "server_cert")]
    pub insecure_dev: bool,
    /// The accounts server for sign-in (spec 9.1, 9.2 H3; Settings ->
    /// Account): its base URL, e.g. https://accounts.example.org, `default`
    /// (the public one, https://ocw.newk.it/id) or `off` (no sign-in,
    /// riding stays anonymous). Default: $OCW_ACCOUNT_SERVER, else the
    /// setting account.server (default: the public one).
    #[arg(long, value_name = "URL")]
    pub account_server: Option<String>,
    /// Sign in with a one-time sign-in code made on the account page
    /// (spec 9.2 *Sign-in from the account page*: *Open in the desktop
    /// app*; valid 2 minutes, used once). Its account replaces any account
    /// kept by this app.
    #[arg(long, value_name = "CODE")]
    pub signin_code: Option<String>,
    /// A link handed over by the system: `ocw://signin?code=CODE` (the
    /// account page's *Open in the desktop app*, as --signin-code).
    #[arg(value_name = "LINK")]
    pub link: Option<String>,
    /// Window size as WIDTHxHEIGHT.
    #[arg(long, default_value = "1280x720", value_parser = parse_size)]
    pub window: (u32, u32),
    /// Borderless fullscreen on the current monitor (ignores --window).
    #[arg(long)]
    pub fullscreen: bool,
    /// Borderless fullscreen on this monitor: index (0, 1, ...), resolution
    /// (2560x1600) or name substring (HDMI). Detected monitors are logged.
    #[arg(long, value_name = "MONITOR")]
    pub monitor: Option<String>,
    /// Test route: hills (steep, changing gradients; the default) or loop
    /// (gentle). With --world: a route of the package by name
    /// (`world-builder gpx` / `route --world`), or an `ocw-graph-route`
    /// file; ridden on the road graph (junction arrows show the route,
    /// another exit leaves it). --world without a route option rides the
    /// package's first route, or a free ride if it has none; with a place
    /// (--start, --start-at, an earth's #LAT,LON) a free ride there.
    #[arg(long, value_name = "NAME|FILE")]
    pub route: Option<String>,
    /// Ride a GPX track or route (spec §2.7): matched onto the road graph of
    /// --world at the start; problems (off-road stretches) are reported.
    #[arg(long, value_name = "PATH", requires = "world")]
    pub route_gpx: Option<PathBuf>,
    /// Ride a route file from `world-builder route` (real roads and terrain).
    #[arg(long, value_name = "PATH")]
    pub route_file: Option<PathBuf>,
    /// World package: a file from `world-builder package`, or a package id
    /// from the local cache (`europe/liechtenstein` or `ID@VERSION`, see
    /// --list-worlds). Terrain, all roads and trees are streamed from it
    /// (use together with --route, --route-file, --route-gpx or
    /// --free-ride; alone it rides the package's first route, else a free
    /// ride; with a place alone a free ride there). It is verified against
    /// its manifest on load (spec §4.7).
    #[arg(long, value_name = "PATH|ID")]
    pub world: Option<String>,
    /// The far view's pyramid (spec 4.7.4 S-3b): the `lod.json` (path or
    /// URL) of the global grid's L1 / L2 tiles, drawn out to the far plane
    /// – L1 within 30 km, L2 within 120 km. Default: a `lod.json` beside
    /// the --world file or grid; `off`: none (today's far terrain only).
    #[arg(long, value_name = "PATH|URL|off")]
    pub far_view: Option<String>,
    /// A world on a files site listed in World → Change world beside the
    /// packages (spec 4.7.4 *Streaming pilot*): NAME|URL[|ROUTE] – the name
    /// shown, what --world takes (a local site's
    /// `…/root.json`, or a package URL) and the route its Ride row starts
    /// (else a free ride). Repeatable; checked when a ride opens it.
    #[arg(long, value_name = "NAME|URL[|ROUTE]")]
    pub streamed_world: Vec<String>,
    /// Accept world packages that are not signed by a trusted key from the
    /// cache too (with a warning). Local files are accepted with a warning
    /// anyway.
    #[arg(long, conflicts_with = "require_signed")]
    pub allow_unsigned: bool,
    /// Refuse world packages that are not signed by a trusted key, also
    /// local files.
    #[arg(long)]
    pub require_signed: bool,
    /// Also trust world packages signed under this root public key file
    /// (repeatable; also every *.pub.json in ~/.config/ocw/trusted-roots/).
    #[arg(long, value_name = "FILE")]
    pub trust_root: Vec<PathBuf>,
    /// Trust the development root keys (always on in debug builds).
    #[arg(long)]
    pub trust_dev_root: bool,
    /// Font folders (spec 3.2.7 *Brand font*): load the `.otf` / `.ttf`
    /// files of DIR instead of the default folders – `<config dir>/fonts`
    /// (~/.config/ocw/fonts) and `fonts/` next to the app. Repeatable;
    /// `--fonts none` loads none (the headings take their open fallback).
    /// The brand font Gobold Uplow found there draws the headings.
    #[arg(long, value_name = "DIR|none")]
    pub fonts: Vec<PathBuf>,
    /// World package cache (default: $OCW_WORLD_CACHE or
    /// ~/.local/share/ocw/worlds).
    #[arg(long, value_name = "DIR")]
    pub world_cache: Option<PathBuf>,
    /// Download a world package into the cache (resumable, verified): the
    /// http(s) URL or local path of its manifest.json. Then exits, unless
    /// --world is given.
    #[arg(long, value_name = "URL")]
    pub fetch_world: Option<String>,
    /// Keep a region of a world on a files site for offline rides (spec
    /// 4.7.4 S-2, *Keep for offline* of a package-based region): the
    /// manifest URL; the package's base and every tile within
    /// --keep-radius-km of --keep-at (default: its first route's start)
    /// are downloaded, checked and kept. Then exits, unless --world is
    /// given.
    #[arg(long, value_name = "URL")]
    pub keep_region: Option<String>,
    /// The kept region's radius around its centre, km.
    #[arg(long, value_name = "KM", default_value_t = 2.0)]
    pub keep_radius_km: f64,
    /// The kept region's centre: package metres X,Z.
    #[arg(long, value_name = "X,Z", value_parser = parse_xz, allow_hyphen_values = true)]
    pub keep_at: Option<(f64, f64)>,
    /// List the world packages in the cache and exit.
    #[arg(long)]
    pub list_worlds: bool,
    /// Free ride on the world package's road graph (spec §2.2.1): choose
    /// the exit at junctions (Delete / Q left, Page Down / E right), U-turn
    /// with U. Needs
    /// --world with a version 2 package (it has the road graph).
    #[arg(long, requires = "world")]
    pub free_ride: bool,
    /// Ride the world package alone: do not join the installed
    /// neighbouring packages its roads continue into (spec §2.2.2).
    #[arg(long, requires = "world")]
    pub no_neighbours: bool,
    /// The chunk cache's limit for worlds streamed from a files site, GB
    /// (setting `world.cache_gb`, spec 4.7.4 S-2).
    #[arg(skip = 5u64)]
    pub world_cache_gb: u64,
    /// More files sites (setting `worlds.extra_hosts`, spec 4.7.1).
    #[arg(skip)]
    pub world_extra_hosts: String,
    /// Decode the whole world package into memory, as before the
    /// streamed world (spec 4.7.4 S-1; for comparisons). By default only
    /// the tiles around the rider and ahead are loaded from the package
    /// file, and those left behind are dropped.
    #[arg(long, requires = "world")]
    pub whole_world: bool,
    /// Free ride start: the road nearest local X,Z metres (x east, z
    /// south of the package origin). Default: a random road (or a fixed one
    /// for --screenshot / --capture runs; see --random-start).
    #[arg(long, value_name = "X,Z", value_parser = parse_xz, allow_hyphen_values = true)]
    pub start: Option<(f64, f64)>,
    /// Free ride start: the road nearest LAT,LON degrees (a place in a
    /// world whose metres are not known before it is open; on the earth, in
    /// any of its regions). Without a road within 3 km the ride does not
    /// load.
    #[arg(long, value_name = "LAT,LON", value_parser = parse_lat_lon, allow_hyphen_values = true, conflicts_with = "start")]
    pub start_at: Option<(f64, f64)>,
    /// The start was picked in the app (a ride switch): without a road
    /// within `START_REACH_M` the ride does not load, instead of starting
    /// somewhere else.
    #[arg(skip)]
    pub start_picked: bool,
    /// Structured workout to ride in ERG mode (spec §2.8): a `.toml`
    /// workout, or an imported `.erg` / `.mrc` file. Loaded and started at
    /// once; the workout clock starts when you pedal.
    #[arg(long, value_name = "FILE")]
    pub workout: Option<PathBuf>,
    /// Functional threshold power in watts, for workout targets in % FTP
    /// (default: the rider profile's FTP, else 200 W).
    #[arg(long, value_parser = parse_ftp)]
    pub ftp: Option<f64>,
    /// Use the virtual trainer even if Bluetooth devices are remembered.
    #[arg(long = "virtual")]
    pub virtual_trainer: bool,
    /// Earn no hearts in this session (kiosk / show mode, spec §14 Phase
    /// 4, 4E); the workshop still works.
    #[arg(long)]
    pub no_hearts: bool,
    /// File with remembered devices of its own (default: the [devices]
    /// section of ocw.toml).
    #[arg(long, value_name = "PATH")]
    pub devices_file: Option<PathBuf>,
    /// A simulated ANT USB stick with these ANT+ sensors instead of a real
    /// stick (spec 14 Phase 17; tests, screenshots): `hr:N:BPM`,
    /// `power:N:W[:RPM]`, separated by commas, e.g. `hr:12345:142`. The
    /// ANT+ network key is still entered (any key works here).
    #[arg(long, value_name = "SENSORS")]
    pub ant_sim: Option<String>,
    /// A simulated Bluetooth stack with these heart-rate straps instead of
    /// the real one (spec 3.4.2; tests, screenshots – the real trainers in
    /// range are not touched): `NAME:RSSI:BPM`, separated by commas, e.g.
    /// `Made-up HR 0002:-58:77`.
    #[arg(long, value_name = "STRAPS")]
    pub ble_sim: Option<String>,
    /// Do not look for an ANT USB stick (ANT+ off).
    #[arg(long)]
    pub no_ant: bool,
    /// Linux: install the udev rule that lets the logged-in user open the
    /// ANT USB stick (/etc/udev/rules.d/60-ocw-ant.rules; asks for the
    /// password with pkexec, then reloads udev) and exit (spec 14 Phase 17
    /// Q8 (b)).
    #[arg(long)]
    pub install_udev_rule: bool,
    /// With --install-udev-rule: replace a different rule in that file
    /// without asking.
    #[arg(long, requires = "install_udev_rule")]
    pub replace_udev_rule: bool,
    /// Share the trainer with a browser on the same network from the start
    /// (the sensor bridge, spec 14 Phase 10, 10D.2; Settings → Devices →
    /// Trainer → Share with a browser).
    #[arg(long)]
    pub share_bridge: bool,
    /// The local config file (default: ocw.toml in the config folder,
    /// ~/.config/ocw/ on Linux; secrets.toml is read next to it). An old
    /// settings.toml given here is converted in place (kept as .bak).
    /// Command-line options override its values for the session.
    #[arg(long, value_name = "PATH")]
    pub settings_file: Option<PathBuf>,
    /// Where the app starts (spec 3.2.8): ask (the start room), local (a
    /// ride on the built-in route at once), server (the room with Join with
    /// a link open) or public (the room, joining the public server). Default:
    /// the room, unless an option decides (--server, --world, --route,
    /// --screenshot, --capture, --cmd, the kiosk's --no-hearts …).
    #[arg(long, value_name = "CHOICE", value_parser = ["ask", "local", "server", "public"])]
    pub start_choice: Option<String>,
    /// For scripts (spec 3.2.8): start in the start room, as a plain start
    /// does, although --screenshot, --capture, --cmd, --exec or --at drive
    /// the app (they ride at once else). An option that names a ride wins
    /// and rides at once: a world, route, server, join link, workout,
    /// --vr, --portrait or the kiosk's --no-hearts.
    #[arg(long, hide = true)]
    pub start_room: bool,
    /// Ride as this rider profile (the local riders of ocw.toml) for this
    /// session, instead of the one chosen under *Rider profiles*.
    #[arg(long, value_name = "NAME")]
    pub rider: Option<String>,
    /// Console commands to run at startup (in addition to autoexec.cfg).
    #[arg(long = "exec", value_name = "FILE")]
    pub exec: Vec<PathBuf>,
    /// Run a console command at startup (repeatable).
    #[arg(long = "cmd", value_name = "COMMAND")]
    pub commands: Vec<String>,
    /// Render the riding rider's portrait (head and shoulders, transparent
    /// background, 512 px PNG; spec 9.2.1 P1) into PATH and exit. The
    /// helmet is off, as on the account; --portrait-helmet keeps it.
    #[arg(long, value_name = "PATH", conflicts_with_all = ["screenshot", "capture"])]
    pub portrait: Option<PathBuf>,
    /// --portrait with the helmet on.
    #[arg(long, requires = "portrait")]
    pub portrait_helmet: bool,
    /// Start at a random point of the route (everyone, bots too). Default:
    /// on, except for --screenshot / --capture runs (reproducible).
    #[arg(long, value_name = "BOOL", action = clap::ArgAction::Set)]
    pub random_start: Option<bool>,
    /// Record the ride and save it as a FIT file on exit (spec §2.8).
    /// Default: on, except for --screenshot / --capture runs.
    #[arg(long, value_name = "BOOL", action = clap::ArgAction::Set)]
    pub record: Option<bool>,
    /// Test runs (spec §2.11): the ride photographer's 20 minutes between
    /// photos run this many times faster.
    #[arg(long, value_name = "FACTOR", default_value_t = 1.0, hide = true)]
    pub photo_time_scale: f64,
    /// Test runs (spec §2.8.1): the Strava recording (S) works without
    /// strava.toml; its activities are saved, nothing is uploaded.
    #[arg(long, hide = true)]
    pub strava_dry_run: bool,
    /// Test runs (spec §2.11): screenshots of the window into DIR whenever
    /// the photographer or the drone is in the rider's view (every 3 s).
    #[arg(long, value_name = "DIR", hide = true)]
    pub photo_chase_shots: Option<PathBuf>,
    /// Pictures of the workshop's pages (spec 14 Phase 4, 4T): a local
    /// wallet where parts cost hearts instead of Training mode, or the pages
    /// as they are signed out or offline.
    #[arg(long, value_name = "STATE", hide = true)]
    pub workshop_as: Option<WorkshopAs>,
    /// Test runs (spec 3.2 *Launch and restart*): start N does step N of
    /// this list one second after the start: `reset`, `adapter` (the
    /// graphics adapter check's restart) or `exit:CODE`
    /// (`scripts/test-relaunch.sh`).
    #[arg(long, value_name = "STEPS", hide = true, value_parser = restart::parse_test_steps)]
    pub relaunch_test: Option<restart::TestSteps>,
    /// Start the ride in real weather (spec §14 Phase 9, S7: the local
    /// server fetches it for the place and the clock's moment). Default:
    /// the setting `weather.real` (on), except for --screenshot / --capture
    /// runs (reproducible).
    #[arg(long, value_name = "BOOL", action = clap::ArgAction::Set)]
    pub real_weather: Option<bool>,
    /// Run a console command once the app has run SECONDS (game time; an
    /// in-app ride switch does not reset it), e.g. `--at "4=rider.lean 15"` (repeatable; for scripted rides).
    #[arg(long = "at", value_name = "SECONDS=COMMAND", value_parser = parse_timed)]
    pub timed: Vec<(f64, String)>,
    /// Save a screenshot to this path after --screenshot-delay seconds, then
    /// exit: JPEG (quality 90) with its time in EXIF, PNG for a .png path.
    #[arg(long, value_name = "PATH")]
    pub screenshot: Option<PathBuf>,
    /// Seconds of riding before the screenshot is taken.
    #[arg(long, default_value_t = 5.0)]
    pub screenshot_delay: f64,
    /// With --screenshot: also save the picture before grading and
    /// tonemapping (linear 16-bit floats, spec 11.4 *HDR capture*) next to
    /// it as .ocwhdr. Fails when the view is not HDR (simple sky).
    #[arg(long, requires = "screenshot")]
    pub screenshot_hdr: bool,
    /// Frame capture: save every frame as DIR/frame_NNNNN.png with game time
    /// advancing exactly 1/--capture-fps per frame (smooth videos even when
    /// rendering is slow), then exit. The server runs stepped, in-process.
    /// Also writes DIR/audio.wav (the game sound, rendered in step with the
    /// frames), DIR/metadata.txt (ffmpeg metadata: creation time, build)
    /// and DIR/still.jpg (the last frame with EXIF).
    #[arg(long, value_name = "DIR", conflicts_with = "screenshot")]
    pub capture: Option<PathBuf>,
    /// Test only (spec 6.2.1): the local server's messages to this app go
    /// through a seeded simulated network (`ocw_server::netsim`): lan,
    /// home-wifi, mobile-4g, transatlantic, bad, reference (5 % loss,
    /// 80 ± 40 ms), reordering. Off by default; never on a remote server.
    #[arg(long, value_name = "PROFILE")]
    pub net_sim: Option<String>,
    /// With --net-sim: an outage START:SECONDS (game time after the
    /// session's start), e.g. 6:1.
    #[arg(long, value_name = "START:SECONDS")]
    pub net_sim_outage: Option<String>,
    /// With --net-sim: the network's seed.
    #[arg(long, default_value_t = 1)]
    pub net_sim_seed: u64,
    /// Frames per second of game time during capture.
    #[arg(long, default_value_t = 25, value_parser = clap::value_parser!(u32).range(1..=120))]
    pub capture_fps: u32,
    /// Seconds of game time to capture.
    #[arg(long, default_value_t = 6.0)]
    pub capture_seconds: f64,
    /// Seconds of game time to ride before capturing starts.
    #[arg(long, default_value_t = 3.0)]
    pub capture_warmup: f64,
    /// Ignore the default arguments file (ocw-desktop.args beside the
    /// executable, or $OCW_ARGS_FILE).
    #[arg(long)]
    pub no_args_file: bool,
    /// Draw as fast as possible instead of waiting for the display's
    /// refresh (benchmarks: the render rate the app could reach).
    #[arg(long)]
    pub no_vsync: bool,
    /// Draw at most this many frames per second (with --no-vsync: the
    /// render rate where the display gives no refresh to wait for).
    #[arg(long, value_name = "FPS")]
    pub max_fps: Option<f64>,
    /// Read the 3D models from this folder instead of the embedded ones
    /// (spec §14 Phase 15, 15D: an artist's export seen at once; also
    /// $OCW_MODELS), e.g. `--models artwork/3dmodels`.
    #[arg(long, value_name = "DIR")]
    pub models: Option<PathBuf>,
    /// Directory for videos (key V, console `video`; default
    /// ~/Videos/OCW/).
    #[arg(long, value_name = "DIR")]
    pub video_dir: Option<PathBuf>,
    /// Log the real render rate (wall-clock frames per second, also during
    /// --capture) every SECONDS: `render rate fps=… worst_ms=… p50_ms=…
    /// p95_ms=…` (mean, longest frame, median and 95th percentile frame).
    #[arg(long, value_name = "SECONDS")]
    pub log_fps: Option<f64>,
    /// Allow a local recorder to attach in this private directory (off by default).
    #[arg(long, value_name = "DIR")]
    pub diagnostics: Option<PathBuf>,
    /// Record every frame's time with what happened in it (tiles built,
    /// pipelines compiled, uploads, snapshots, jumps) and write perf.json
    /// (the summary, the frame-rate rules, the verdict) and frames.json
    /// (every frame) to PATH – a folder, or the perf.json file – every
    /// 10 s and at the exit (spec 11.4.2 S5; console `perf`).
    #[arg(long, value_name = "PATH")]
    pub perf_log: Option<PathBuf>,
    /// Whether --perf-log also takes the GPU's time per pass (shadows,
    /// opaque, transparent, sky, post …; timestamp queries, console `perf
    /// gpu`): on (the default) or off, to compare a run without them
    /// (spec 11.4.2 *GPU pass times*). Without --perf-log never.
    #[arg(long, value_name = "on|off", value_parser = ["on", "off"], default_value = "on")]
    pub gpu_times: String,
    /// What the frame-rate target of `perf` / --perf-log is for: desktop
    /// or kiosk (both 60 fps; spec 11.4.2 Q1). Default: desktop, a
    /// headset's own rate in VR.
    #[arg(long, value_name = "APP", value_parser = ["desktop", "kiosk"])]
    pub perf_app: Option<String>,
    /// Profile the frames into the log, flat or in VR (spec 14I
    /// *Profiling*): every 10 s `prof` lines say where a frame's time goes
    /// (by part, the GPU by pass, the visible meshes, long frames), and a
    /// summary at the exit. `sweep` also turns parts of the scene off one
    /// after the other after 20 s and logs a table. Console: `vrprofile`.
    #[arg(long, value_name = "MODE", value_parser = ["on", "sweep"], num_args = 0..=1, default_missing_value = "on")]
    pub frame_profile: Option<String>,
    /// Leave parts of the scene out, to see what they cost: shadows,
    /// plants, buildings, riders, traffic, far, renderscale=0.2…1 (a
    /// smaller window); comma-separated. Console: `vrprofile hide|show`.
    #[arg(long, value_name = "PARTS", value_parser = parse_profile_off)]
    pub profile_off: Option<String>,
    /// No sound: do not open an audio output (also off during --capture,
    /// whose game time does not run in real time, and with the environment
    /// variable `OCW_AUDIO=off`, which every test script sets: spec 11.4).
    #[arg(long)]
    pub no_audio: bool,
    /// The voice echo test (spec §7 *Echo bot*): an Echo rider stands on
    /// the road; near it, your microphone is played back from its place
    /// after a delay (`voice.echo`, Settings → Audio → Voice).
    #[arg(long)]
    pub echo_bot: bool,
    /// Write the steering debug log for this run (spec 5.2.1 *Steering
    /// debug log*): one JSON line per frame (at most 50 a second) with the
    /// steering source, the steering plate's angles, the intent and the
    /// rider as predicted and confirmed, plus junction, link and device
    /// events, to `<data dir>/ocw/logs/steering-YYYYMMDD-HHMMSS.jsonl`.
    /// Also the setting `debug.steering_log` and `steering.log on|off`.
    /// The environment variable `OCW_STEERING_LOG_DIR` names the folder
    /// instead (the kiosk uses `/var/tmp/ocw/logs`); a folder that cannot
    /// be written falls back to the default one.
    #[arg(long)]
    pub steering_log: bool,
    /// Ride in a VR headset (spec §14 Phase 11, X1): an OpenXR session
    /// (Oculus Link with the Meta Quest Link app as the OpenXR runtime,
    /// SteamVR, Monado); the monitor keeps a mirror (`vr mirror`). Needs
    /// the `vr` build; without a runtime or headset the app runs as before
    /// and says why. Also the setting `vr.enabled`.
    #[arg(long, conflicts_with = "vr_sim")]
    pub vr: bool,
    /// VR: the OpenXR runtime (spec 14 Phase 11, 11E Q18 (b)): `system`
    /// (the loader's active runtime), `wivrn` (its Flatpak or a distro
    /// install), `monado` (both Linux only) or the path of a runtime
    /// manifest (openxr_*.json). Set for this run only (XR_RUNTIME_JSON),
    /// never as the system's active runtime; an XR_RUNTIME_JSON in the
    /// environment wins. Also the setting `vr.runtime`.
    #[arg(long, value_name = "RUNTIME", default_value = "system")]
    pub vr_runtime: String,
    /// VR without a headset: both eye views from a simulated head, side by
    /// side on the monitor, with the bike computer (tests, screenshots).
    #[arg(long)]
    pub vr_sim: bool,
    /// `--vr-sim`: each simulated eye's size in pixels (e.g. 1440x1600);
    /// the head then keeps still and a screenshot is the left eye, as in
    /// a headset.
    #[arg(long, value_name = "WxH", value_parser = parse_eye, requires = "vr_sim")]
    pub vr_sim_eye: Option<UVec2>,
    /// VR: turn the view down by DEG degrees (the bike computer in a
    /// screenshot; `vr look-down`). Only for screenshots: in a worn headset
    /// it tilts the world.
    #[arg(long, value_name = "DEG", default_value_t = 0.0)]
    pub vr_look_down: f32,
    /// VR: the eye images at this share of their size (the runtime's
    /// recommended size, at most the panel's; 0.5 – 1.5). Default 0.9
    /// (v4.71: 1303 × 1440 on the Quest 1 – Weela's GPU reaches the 72 Hz
    /// only so; 1 for a faster GPU).
    #[arg(long, value_name = "SCALE", default_value_t = 0.9)]
    pub vr_render_scale: f32,
}

impl Args {
    /// The audio output for this run (spec §3.3; `OCW_AUDIO=off` from the
    /// test scripts, spec 11.4).
    pub fn audio_backend(&self) -> audio::Backend {
        self.audio_backend_with(ocw_core::audio_env::devices_off())
    }

    /// [`Self::audio_backend`] with the environment's verdict given.
    fn audio_backend_with(&self, env_off: bool) -> audio::Backend {
        if env_off || self.no_audio || self.capture.is_some() {
            audio::Backend::Null
        } else {
            audio::Backend::Device
        }
    }

    /// A link the system handed over (the desktop entry's `%u`) that is a
    /// join link (`ocw://HOST?cert=…`, spec 6.2): taken as `--join`.
    pub fn adopt_link(&mut self) {
        if let Some(l) = &self.link
            && l.starts_with("ocw://")
            && ocw_auth::client::signin_code_of_link(l).is_none()
            && self.join.is_none()
            && self.server.is_none()
            && self.capture.is_none()
        {
            self.join = self.link.take();
        }
    }

    /// The account page's one-time sign-in code of this start (spec 9.2):
    /// `--signin-code CODE`, else an `ocw://signin?code=CODE` link handed
    /// over by the system. Another link: an error.
    pub fn signin_code(&self) -> Result<Option<String>, String> {
        if let Some(c) = self.signin_code.as_deref().filter(|c| !c.trim().is_empty()) {
            return Ok(Some(c.trim().to_owned()));
        }
        match self.link.as_deref() {
            None => Ok(None),
            Some(l) => ocw_auth::client::signin_code_of_link(l)
                .map(Some)
                .ok_or_else(|| {
                    format!("not a sign-in link: {l} (expected ocw://signin?code=CODE)")
                }),
        }
    }
}

fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s.split_once('x').ok_or("expected WIDTHxHEIGHT")?;
    Ok((
        w.parse().map_err(|_| "bad width")?,
        h.parse().map_err(|_| "bad height")?,
    ))
}

/// `--vr-sim-eye 1440x1600`: 16 to 8192 px each way.
fn parse_eye(s: &str) -> Result<UVec2, String> {
    let (w, h) = parse_size(s)?;
    let ok = 16..=8192;
    if ok.contains(&w) && ok.contains(&h) {
        Ok(UVec2::new(w, h))
    } else {
        Err("an eye is 16 to 8192 px wide and high".into())
    }
}

fn parse_ftp(s: &str) -> Result<f64, String> {
    match s.trim().parse::<f64>() {
        Ok(w) if (50.0..=600.0).contains(&w) => Ok(w),
        Ok(w) => Err(format!("{w} W: expected 50–600 W")),
        Err(e) => Err(format!("{s}: {e}")),
    }
}

fn parse_xz(s: &str) -> Result<(f64, f64), String> {
    let (x, z) = s.split_once(',').ok_or("expected X,Z")?;
    let p = |v: &str| v.trim().parse::<f64>().map_err(|e| format!("{v}: {e}"));
    Ok((p(x)?, p(z)?))
}

fn parse_lat_lon(s: &str) -> Result<(f64, f64), String> {
    ocw_worldstore::stream::grid::parse_lat_lon(s)
        .ok_or_else(|| "expected LAT,LON in degrees".into())
}

/// This binary's build id (version, commit, profile; see `build_id`), shown
/// in the HUD and by `--version`.
pub fn build_id() -> &'static str {
    static ID: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        build_id::build_id(
            env!("CARGO_PKG_VERSION"),
            env!("OCW_COMMIT"),
            cfg!(debug_assertions),
        )
    });
    &ID
}

/// The font folders (spec 3.2.7 *Brand font*): `--fonts DIR …` (`none`:
/// none), else `<config dir>/fonts` and `fonts/` next to the executable
/// (where a release may bundle the brand font, behind its flag).
fn font_dirs(args: &Args) -> Vec<PathBuf> {
    if !args.fonts.is_empty() {
        return args
            .fonts
            .iter()
            .filter(|d| d.as_os_str() != "none")
            .cloned()
            .collect();
    }
    let mut dirs: Vec<PathBuf> = config::config_dir()
        .map(|d| d.join("fonts"))
        .into_iter()
        .collect();
    if let Some(next_to_app) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|p| p.join("fonts")))
    {
        dirs.push(next_to_app);
    }
    dirs
}

/// Hands the font folders' files to the text (the headings take the brand
/// font from there; without it their open fallback).
fn queue_fonts(args: Res<Args>, mut extra: ResMut<ocw_render::font::ExtraFonts>) {
    for dir in font_dirs(&args) {
        extra.queue.extend(ocw_render::font::read_font_dir(&dir));
    }
}

/// How wgpu sub-allocates GPU memory (spec 11.4.2 S9 *World switch frees
/// the old world*). wgpu's default (`performance`: Vulkan / DX12 memory
/// blocks of 128 – 256 MB) kept every block a tile was still using after
/// a world switch: the app's VRAM grew by about 210 MB a round trip
/// (2.3 → 3.1 GB over five on leela) while Bevy's own textures and buffers
/// stayed at 1.27 GB. The app uses `usage` (blocks of 8 – 64 MB): 1.6 →
/// 1.8 GB, the same frame times. `OCW_GPU_MEMORY` = `performance`,
/// `usage` or `MIN-MAX` in MB chooses another.
fn gpu_memory_hints() -> bevy::render::settings::MemoryHints {
    gpu_memory_hints_of(std::env::var("OCW_GPU_MEMORY").ok().as_deref())
}

fn gpu_memory_hints_of(v: Option<&str>) -> bevy::render::settings::MemoryHints {
    use bevy::render::settings::MemoryHints;
    const MB: u64 = 1024 * 1024;
    match v.map(str::trim) {
        Some("performance") => MemoryHints::Performance,
        Some(range) if range.contains('-') => {
            let mut parts = range.splitn(2, '-').map(|p| p.trim().parse::<u64>());
            match (parts.next(), parts.next()) {
                (Some(Ok(a)), Some(Ok(b))) if a > 0 && a <= b => MemoryHints::Manual {
                    suballocated_device_memory_block_size: a * MB..b * MB,
                },
                _ => MemoryHints::MemoryUsage,
            }
        }
        _ => MemoryHints::MemoryUsage,
    }
}

/// jemalloc on Linux, as the game server's (spec 11.5 *Memory*): the app
/// frees and makes world data all the time while it rides – tiles streamed
/// in and dropped, their meshes built on the task pool's threads – and
/// glibc's malloc kept much of what it freed in its per-thread arenas
/// (the desktop's resident memory grew by about 1 GB in the first minutes
/// on the Black Forest north grid, 2026-12-15). jemalloc gives freed pages
/// back within seconds (its background thread; `thp:never` built in
/// through `.cargo/config.toml`).
#[cfg(target_os = "linux")]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

fn main() -> AppExit {
    // Windows: a start from Explorer gets no console window (one from a
    // terminal keeps the terminal's).
    winconsole::hide_own_console();
    let (argv, defaults) = argsfile::args_os();
    if let Some(msg) = &defaults {
        eprintln!("{msg}");
    }
    let matches = Args::command().get_matches_from(argv);
    let mut args = Args::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    args.adopt_link();
    if args.relaunch_test.is_some() || restart::launch_index() > 0 {
        eprintln!(
            "ocw-desktop: process {}, start {}",
            std::process::id(),
            restart::launch_index()
        );
    }
    if args.install_udev_rule {
        std::process::exit(ant_access::cli(args.replace_udev_rule));
    }
    if let Some(host) = &args.check_server {
        // Without HOST: --join's link, else the public server.
        let host = match (host.as_str(), args.join.as_deref()) {
            ("", Some(j)) if j != "public" => j.to_owned(),
            _ => host.clone(),
        };
        std::process::exit(netcheck::cli(
            &host,
            ocw_client::public::default_join_info(),
        ));
    }
    // ocw.toml (spec 3.2.4; the old files migrated into it once) with the
    // settings and the local riders (spec 3.2.1): before anything reads
    // the options they fill in.
    let loaded = settings::load(&mut args, &matches);
    let diagnostics =
        ocw_diagnostics::arm(args.diagnostics.as_deref(), ocw_diagnostics::Role::Desktop);
    // `server = testing` (spec 11.6.1): the test server is what the ride
    // server's and the accounts server's `default` name.
    if let ocw_client::settings::Value::Text(s) =
        loaded.settings.value(ocw_client::public::SERVER_SETTING)
        && let Some(server) = ocw_client::public::Server::parse(&s)
    {
        ocw_client::public::select(server);
    }
    // The streamed world's cache and files sites (spec 4.7.4 S-2): read
    // when a ride opens its world.
    if let ocw_client::settings::Value::Int(gb) = loaded.settings.value("world.cache_gb") {
        args.world_cache_gb = gb.clamp(1, 500) as u64;
    }
    args.world_extra_hosts = loaded
        .settings
        .value("worlds.extra_hosts")
        .to_string()
        .replace("none", "");
    for n in &loaded.migrated {
        eprintln!("config: moved {n}");
    }
    for w in &loaded.warnings {
        eprintln!("settings: {w}");
    }
    // A published per-region grid is gone (spec 4.7.5): its place on the
    // earth, else the app starts without it and says so.
    let gone = ride::retired::at_the_start(&mut args);
    if let Some(ride::retired::AtStart::Gone(why)) = &gone {
        eprintln!("--world: {why}");
    }
    worlds::handle_cli(&args);
    if let Some(dir) = &args.models
        && !ocw_assets::library::use_folder(dir)
    {
        warn!("--models: the models were already read");
    }
    // Desktop entry and icons for menus, docks and file managers (not for
    // the headless screenshot / capture runs).
    #[cfg(target_os = "linux")]
    if args.screenshot.is_none() && args.capture.is_none() && args.portrait.is_none() {
        match icon::install_desktop_integration() {
            Ok(0) => {}
            Ok(n) => info!("desktop integration: {n} files written"),
            Err(e) => warn!("desktop integration: {e}"),
        }
    }
    // `--world` signed by a user key nobody here trusts (spec §4.7 *User
    // keys*): start on the built-in loop with the trust dialog open; the
    // ride switches to the world once the key is trusted.
    let consent = worlds::startup_consent(&args);
    // The far view's index, before the world is opened: a grid zone it
    // draws needs no coarse far level (`worlds::far_level_spacing`).
    let far_index = worlds::far_view_index(&args);
    worlds::far_view_loaded(far_index.clone());
    // The start room (spec 3.2.8): no ride is loaded.
    let room = start::start_mode(&args) == start::StartMode::Room;
    let setup = (!room).then(|| {
        let mut build = args.clone();
        if consent.is_some() {
            build.world = None;
            build.route = None;
            build.free_ride = false;
        }
        ride::setup::build(&build).unwrap_or_else(|e| {
            // A world for a newer app (spec 4.7.5 E4a): the notice first.
            if let Some(n) = ocw_world::grid::format::update_notice(&e) {
                eprintln!("{n}");
            }
            eprintln!("{e}");
            std::process::exit(1);
        })
    });
    // VR (spec §14 Phase 11): OpenXR makes the GPU device, so it starts
    // before the renderer.
    let mut vr_start = vr::prepare(&args);
    let mut app = App::new();
    app.insert_resource(loaded.settings)
        .insert_resource(loaded.riders)
        .insert_resource(settings::LoadWarnings(loaded.warnings))
        .insert_resource(settings::Migrated(loaded.migrated));
    if let Some(files) = loaded.files {
        app.insert_resource(files);
    }
    // A ride alone is Training mode (spec 3.2.4 Q4): every bike and all
    // gear, no hearts. Campaign mode is postponed.
    app.insert_resource(if args.workshop_as.is_some() {
        workshop::PlayMode::default()
    } else {
        workshop::PlayMode::Training
    });
    match args.workshop_as {
        Some(WorkshopAs::SignedOut) => {
            app.insert_resource(workshop::ShownAccess(workshop::order::Access::SignedOut));
        }
        Some(WorkshopAs::Offline) => {
            app.insert_resource(workshop::ShownAccess(workshop::order::Access::Offline));
        }
        _ => {}
    }
    // Started into the workshop (`--cmd "workshop open"`): the start
    // cover hides the ride until the workshop's scene is there (3.2
    // *Start*; the user, 2026-12-01); the start room's too.
    if room || starts_in_workshop(&args.commands) {
        app.insert_resource(ocw_ui::start_cover::StartCover::new(
            ocw_ui::start_cover::CoverFor::Workshop,
        ));
    }
    let route = start::insert_start(app.world_mut(), setup);
    // With a headset the frames are paced by the headset, not the monitor.
    let vsync = !args.no_vsync && !vr_start.paced_by_headset();
    let mut plugins = DefaultPlugins
        // macOS app bundle: log to ~/Library/Logs/OCW (no terminal).
        .set(bevy::log::LogPlugin {
            fmt_layer: logfile::fmt_layer,
            // Keep the VR log panel (spec 14I) and the Linux file even
            // when the recorder also receives the same events.
            custom_layer: if diagnostics.is_some() {
                diagnostics::log_layer
            } else {
                logfile::custom_layer
            },
            // LiveKit's own chatter (its engine, signalling and WebRTC)
            // only from warnings on: our "voice: …" lines say what the
            // voice connection does, the "game server: …" lines the game's
            // (the user could not tell them apart, 2026-11-29). RUST_LOG
            // still overrides it.
            filter: format!(
                "{},{}",
                bevy::log::DEFAULT_FILTER,
                logfile::VOICE_LIBS_FILTER
            ),
            ..default()
        })
        .set(WindowPlugin {
            primary_window: Some(Window {
                title: "Open Cycling World".into(),
                // App id (Wayland) / WM_CLASS (X11): the desktop entry and its icon.
                name: Some(icon::APP_ID.into()),
                resolution: WindowResolution::new(args.window.0, args.window.1),
                present_mode: if vsync {
                    PresentMode::AutoVsync
                } else {
                    PresentMode::AutoNoVsync
                },
                mode: if args.fullscreen {
                    WindowMode::BorderlessFullscreen(MonitorSelection::Current)
                } else {
                    WindowMode::Windowed
                },
                ..default()
            }),
            ..default()
        });
    if let Some(render) = vr_start.render_plugin() {
        plugins = plugins.set(render);
    } else {
        plugins = plugins.set(bevy::render::RenderPlugin {
            render_creation: bevy::render::settings::WgpuSettings {
                memory_hints: gpu_memory_hints(),
                ..default()
            }
            .into(),
            ..default()
        });
    }
    if let Some(index) = far_index {
        info!("far view: {index}");
        // The tiles of regions kept for offline rides first (R-2).
        let kept = ocw_worldstore::regions::files::DirStore::new(
            ocw_worldstore::regions::files::default_dir(),
        );
        // The signed root and manifests of a site kept beside the stream's
        // (spec 4.7.4 S-3c): a kept world's far view also starts offline.
        let meta = ocw_worldstore::stream::disk::meta_dir(worlds::cache(&args).root());
        let params = worlds::far_view_params(&args, &index);
        app.insert_resource(
            ocw_ui::far_view::FarViewLoader::new(
                index,
                Box::new(ocw_ui::far_view::NativeFetch { keep: Some(meta) }),
            )
            .with_local(Box::new(move |key| kept.get(key)))
            .with_params(params),
        );
    }
    app.add_plugins(plugins)
        // The client prediction runs in FixedUpdate at the same rate as the server tick.
        .insert_resource(Time::<Fixed>::from_hz(f64::from(SIM_TICK_HZ)))
        .insert_resource(args.clone())
        .insert_resource(start::NotStarted(gone))
        .insert_resource(VersionLabel(build_id().to_string()))
        // In a headset session never more frames than the headset shows
        // (v4.71): `xrWaitFrame` paces the frame loop, but while the
        // headset is off (no frame loop) or a wait is skipped the app ran
        // uncapped with the window's vsync off – the GPU flat out, a laptop
        // on battery drained (Weela, 2026-11-17). `--max-fps` still wins.
        .insert_resource(ocw_render::frame_rate::FrameLimit::new(
            args.max_fps.or(vr_start.headset_hz()),
        ))
        .insert_resource(ocw_render::frame_rate::LogRenderRate(
            args.log_fps.filter(|s| *s > 0.0),
        ))
        // World → Regions downloads from this computer's world files
        // (spec 4.7.4 R-2).
        .insert_resource(regions::downloads(&args))
        // The frame-time recorder (spec 11.4.2 S5): what it is for and
        // `--perf-log`.
        .insert_resource(ocw_ui::perf::PerfContext {
            app: match args.perf_app.as_deref() {
                Some("kiosk") => Some(ocw_client::perf::PerfApp::Kiosk),
                Some("desktop") => Some(ocw_client::perf::PerfApp::Desktop),
                _ => None,
            },
            build: build_id().to_string(),
        })
        // The render distance's dynamic mode holds still in screenshot and
        // capture runs: reproducible pictures (spec §14 Phase 10, 10G).
        .insert_resource(ocw_ui::view_distance::ViewDistanceContext {
            frozen: args.screenshot.is_some() || args.capture.is_some(),
            headset_hz: vr_start.headset_hz(),
        })
        // A screenshot never catches a half-closed eye by accident (spec 14
        // Phase 4 Q33 (b)): the eyes stay open unless `blink` asks for a
        // blink; videos (--capture) blink as scheduled.
        .insert_resource(ocw_render::riders::BlinkControl(
            if args.screenshot.is_some() {
                ocw_assets::blink::Control::Open
            } else {
                ocw_assets::blink::Control::Auto
            },
        ))
        .add_systems(Startup, || info!("Open Cycling World {}", build_id()))
        .add_plugins(OcwRenderPlugins)
        .add_systems(Startup, queue_fonts)
        .add_plugins(settings::SettingsPlugin)
        .add_plugins(audio::GameAudioPlugin {
            backend: args.audio_backend(),
        })
        .add_plugins((
            connection::ConnectionPlugin { route },
            devices::DevicesPlugin,
            bridge::BridgePlugin,
            input::InputPlugin,
            god::GodPlugin,
            automation::AutomationPlugin,
            ocw_render::platform::PlatformPlugin,
            monitor::MonitorPlugin,
            icon::IconPlugin,
        ))
        // The OCW folder (spec 3.2.4a): `files.home`, the moves.
        .add_plugins(home::HomePlugin { home: None })
        .add_plugins((
            recording::RecordingPlugin::default(),
            strava::StravaPlugin::default(),
            // The activities' folders (spec 3.2.4a).
            activities::ActivitiesPlugin,
            // The ride photographer's photos (spec §2.11).
            photos::PhotosPlugin,
            restart::RestartPlugin,
            surface::SurfaceGuardPlugin,
            video::VideoPlugin,
            worlds::WorldsPlugin,
            menu::MenuPlugin,
            workout::WorkoutPlugin,
            ride::RidePlugin,
            voice::VoicePlugin,
            timemachine::TimeMachinePlugin,
            weather::WeatherPlugin,
            workshop::WorkshopPlugin,
        ))
        // The likely next ride is loaded in the start room (3.2.8 stage 10).
        .insert_resource(ride::ahead::LoadsAhead)
        .add_plugins(graphics_memory::GraphicsMemoryPlugin)
        // The streamed world (spec 4.7.4 S-1).
        .add_plugins(world_stream::WorldStreamPlugin)
        // The workshop's photo wall (spec 14 Phase 4, 4P W-P4).
        .add_plugins(photo_wall::PhotoWallPlugin)
        .add_plugins(ocw_ui::start_cover::StartCoverPlugin)
        // The region picker's globe (spec 4.7.4 R-3), shared with the
        // browser app.
        .add_plugins(ocw_ui::globe::GlobePlugin)
        // The far view from the grid's pyramid (spec 4.7.4 S-3b).
        .add_plugins(ocw_ui::far_view::FarViewPlugin)
        .add_plugins((
            // The camera's shake setting and guided paths (spec §14 Phase 12C,
            // Phase 13 G5) and the rider list (13E).
            camera_path::CameraPathPlugin,
            riders_page::RidersPagePlugin,
            // Sign-in with Google or Strava (spec §9.1): Settings -> Account.
            account::AccountPlugin::default(),
            // `display.quality` and the console's `quality` / `gpu` (spec §14
            // Phase 10 B7; auto is High here: the desktop's look).
            ocw_ui::quality::QualityPlugin,
            // Touch steering on Windows / Linux touch screens (spec §3.2.3
            // Q6), shared with the browser app.
            ocw_ui::touch::TouchSteerPlugin,
            // What `--start-choice` opens (spec 3.2.8).
            start::StartPlugin,
        ))
        .add_systems(Startup, startup_commands)
        .add_systems(Update, timed_commands);
    vr::add(&mut app, vr_start, args.vr_look_down, args.vr_sim_eye);
    // The frame profile (spec 14I), the same as the browser's.
    app.add_plugins(ocw_ui::profile::ProfilePlugin {
        options: profile_options(&args),
        host: ocw_ui::profile::ProfileHost::desktop(),
    })
    .add_systems(Update, ocw_ui::profile::scale_window);
    let finish_capture = diagnostics.as_ref().map(|_| diagnostics::install(&mut app));
    if let Some(request) = consent {
        let line = ride::choice::RideChoice::from_args(&args).to_line();
        let msg = ocw_ui::trust::ask(app.world_mut(), request, Some(line), None, false);
        eprintln!("{msg}");
    }
    if let Some(steps) = &args.relaunch_test {
        app.insert_resource(steps.clone());
    }
    if let Some(path) = &args.perf_log {
        app.insert_resource(ocw_ui::perf::PerfLog::new(path.clone()));
        if args.gpu_times == "on" {
            app.add_plugins(ocw_ui::perf::GpuTimesPlugin);
        }
    }
    let exit = app.run();
    if let Some(finish) = finish_capture {
        finish();
    }
    drop(diagnostics);
    let surface_adapter = surface::restart_adapter();
    if surface_adapter.is_some() || restart::requested() {
        // Everything is shut down (ride saved, devices stopped): start afresh.
        drop(app);
        let e = match &surface_adapter {
            // The adapter could not present to the window: once more on one
            // that can (see `surface`).
            Some(adapter) => restart::exec_restart_with(&[
                ("WGPU_ADAPTER_NAME", adapter.as_str()),
                (surface::RETRY_ENV, "1"),
            ]),
            None => restart::exec_restart(),
        };
        eprintln!("restart failed: {e}");
    }
    exit
}

/// Where everyone starts on the route, in metres (`--random-start`).
pub fn start_point(args: &Args, route: &Route) -> f64 {
    let random = args
        .random_start
        .unwrap_or(args.screenshot.is_none() && args.capture.is_none());
    if !random {
        return 0.0;
    }
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let start = random_start_m(route.length(), route.is_loop(), seed);
    info!("random start at {:.2} km", start / 1000.0);
    start
}

/// A start `seed` picks on a route of `length` m; on a route that ends,
/// at least 1 km before the end (or the start, if it is shorter).
pub fn random_start_m(length: f64, is_loop: bool, seed: u64) -> f64 {
    let usable = if is_loop {
        length
    } else {
        (length - 1000.0).max(0.0)
    };
    // SplitMix64 step: spreads close seeds (clock nanoseconds) evenly.
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    usable * (z >> 11) as f64 / (1u64 << 53) as f64
}

/// `--profile-off`'s list, checked.
fn parse_profile_off(s: &str) -> Result<String, String> {
    ocw_client::profile::Options::default().leave_out(s)?;
    Ok(s.to_string())
}

/// The frame profile's options from `--frame-profile` and `--profile-off`.
fn profile_options(args: &Args) -> ocw_client::profile::Options {
    let mut o = ocw_client::profile::Options::default();
    if let Some(mode) = &args.frame_profile {
        o.set("vrprofile", mode);
    }
    if let Some(parts) = &args.profile_off {
        // Checked when the command line was read.
        let _ = o.leave_out(parts);
    }
    o
}

/// `SECONDS=COMMAND` of `--at`.
fn parse_timed(s: &str) -> Result<(f64, String), String> {
    let (t, cmd) = s.split_once('=').ok_or("expected SECONDS=COMMAND")?;
    let t: f64 = t.trim().parse().map_err(|e| format!("{t}: {e}"))?;
    if t.is_nan() || t < 0.0 || cmd.trim().is_empty() {
        return Err("expected SECONDS >= 0 and a command".into());
    }
    Ok((t, cmd.trim().to_string()))
}

/// Whether a console command takes a picture (`--at`: it waits for its
/// light, [`ocw_render::picture_gate`]).
fn takes_picture(cmd: &str) -> bool {
    let mut words = cmd.split_whitespace();
    match words.next() {
        Some("screenshot" | "shot.hdr" | "vr.shot") => true,
        Some("video") => words.next() == Some("start"),
        _ => false,
    }
}

/// Queues the `--at` commands whose time has come (each once). While a
/// picture waits for its light their clock stands, so what comes after it
/// comes after it.
fn timed_commands(
    args: Res<Args>,
    time: Res<Time>,
    gate: Option<ResMut<ocw_render::picture_gate::PictureGate>>,
    (mut done, mut held): (Local<usize>, Local<f64>),
    mut console: ResMut<ConsoleState>,
) {
    let mut gate = gate;
    let mut due: Vec<&(f64, String)> = args.timed.iter().collect();
    due.sort_by(|a, b| a.0.total_cmp(&b.0));
    while let Some((t, cmd)) = due.get(*done)
        && *t <= time.elapsed_secs_f64() - *held
    {
        if takes_picture(cmd) && gate.as_deref_mut().is_some_and(|g| !g.ask()) {
            *held += time.delta_secs_f64();
            return;
        }
        console.queue(cmd.clone());
        *done += 1;
    }
}

/// Enables dev commands (local server) and queues the settings' commands,
/// Whether the startup commands open the workshop (`workshop open`,
/// `workshop mirror`, `workshop.dress …`).
fn starts_in_workshop(commands: &[String]) -> bool {
    commands.iter().any(|c| {
        let c = c.trim();
        c == "workshop open" || c == "workshop mirror" || c.starts_with("workshop.dress")
    })
}

/// autoexec / --exec / --cmd (in this order: later ones win).
fn startup_commands(
    args: Res<Args>,
    settings: Option<Res<settings::UserSettings>>,
    mut console: ResMut<ConsoleState>,
) {
    // Dev commands only on the in-process local server (spec §2.9); a
    // remote server refuses them anyway.
    console.permission = if args.server.is_some() {
        Permission::User
    } else {
        Permission::Dev
    };
    if let Some(s) = settings {
        for line in s.settings.startup_commands() {
            console.queue(line);
        }
    }
    // Relative to the working directory, which is `/` for an app started
    // from Finder: the macOS app bundle does not read one.
    // `--join LINK`: the runtime join of Ride -> Join (spec §3.2.1).
    if let Some(link) = &args.join {
        console.queue(ride::join::startup_line(link));
    }
    if std::path::Path::new("autoexec.cfg").exists() {
        console.queue("exec autoexec.cfg");
    }
    for file in &args.exec {
        console.queue(format!("exec \"{}\"", file.display()));
    }
    for cmd in &args.commands {
        console.queue(cmd.clone());
    }
    if let Some(p) = &args.portrait {
        console.queue(portrait_line(p, args.portrait_helmet));
    }
}

/// `--portrait PATH`: the console line that renders it and exits.
fn portrait_line(path: &std::path::Path, helmet: bool) -> String {
    format!(
        "portrait \"{}\" --exit{}",
        path.display(),
        if helmet { " --helmet" } else { "" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Started into the workshop: the start cover (3.2 *Start*).
    #[test]
    fn workshop_start_commands_are_recognised() {
        let c =
            |v: &[&str]| starts_in_workshop(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(c(&["hud on", "workshop open"]));
        assert!(c(&["workshop mirror"]));
        assert!(c(&["workshop.dress torso"]));
        assert!(!c(&["hud on", "teleport 3"]));
        assert!(!c(&["workshop.ride_window off"]));
    }

    /// `--portrait PATH` (spec 9.2.1 P1): the console line, the helmet
    /// only with --portrait-helmet, not with a screenshot run.
    #[test]
    fn signin_code_option_and_links() {
        let code = |argv: &[&str]| {
            let mut a =
                Args::parse_from(std::iter::once("ocw-desktop").chain(argv.iter().copied()));
            a.adopt_link();
            (a.signin_code(), a.join)
        };
        assert_eq!(code(&[]), (Ok(None), None));
        assert_eq!(
            code(&["--signin-code", " BCDF-GHJK-LMNP "]),
            (Ok(Some("BCDF-GHJK-LMNP".into())), None)
        );
        assert_eq!(
            code(&["ocw://signin?code=BCDFGHJKLMNP"]),
            (Ok(Some("BCDFGHJKLMNP".into())), None)
        );
        // A join link handed over by the system joins.
        let (c, join) = code(&["ocw://ride.example.org:47800?cert=ab"]);
        assert_eq!(c, Ok(None));
        assert_eq!(
            join.as_deref(),
            Some("ocw://ride.example.org:47800?cert=ab")
        );
        assert!(code(&["https://example.org"]).0.is_err());
    }

    #[test]
    fn portrait_option() {
        let a = Args::parse_from(["ocw-desktop", "--portrait", "out dir/p.png"]);
        assert_eq!(
            a.portrait.as_deref(),
            Some(std::path::Path::new("out dir/p.png"))
        );
        assert_eq!(
            portrait_line(a.portrait.as_deref().unwrap(), a.portrait_helmet),
            "portrait \"out dir/p.png\" --exit"
        );
        let a = Args::parse_from(["ocw-desktop", "--portrait", "p.png", "--portrait-helmet"]);
        assert!(
            portrait_line(a.portrait.as_deref().unwrap(), a.portrait_helmet)
                .ends_with("--exit --helmet")
        );
        assert!(Args::try_parse_from(["ocw-desktop", "--portrait-helmet"]).is_err());
        assert!(
            Args::try_parse_from([
                "ocw-desktop",
                "--portrait",
                "p.png",
                "--screenshot",
                "s.jpg"
            ])
            .is_err()
        );
        assert_eq!(
            start::decided_by(&Args::parse_from(["ocw-desktop", "--portrait", "p.png"])),
            Some("--portrait")
        );
    }

    #[test]
    fn remote_server_options() {
        let a = Args::parse_from(["ocw-desktop"]);
        assert_eq!(a.server, None);
        let a = Args::parse_from([
            "ocw-desktop",
            "--server",
            "127.0.0.1:5000",
            "--insecure-dev",
        ]);
        assert_eq!(a.server.as_deref(), Some("127.0.0.1:5000"));
        assert!(a.insecure_dev);
        // Trust options need --server; a pin and --insecure-dev exclude
        // each other; capture runs stay local (stepped server).
        for bad in [
            &["ocw-desktop", "--insecure-dev"][..],
            &["ocw-desktop", "--server-cert", "ab"],
            &[
                "ocw-desktop",
                "--server",
                "h",
                "--server-cert",
                "ab",
                "--insecure-dev",
            ],
            &["ocw-desktop", "--server", "h", "--capture", "dir"],
        ] {
            assert!(Args::try_parse_from(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn audio_is_off_for_capture_and_no_audio() {
        let a = |v: &[&str]| Args::parse_from(v).audio_backend_with(false);
        assert_eq!(a(&["ocw-desktop"]), audio::Backend::Device);
        assert_eq!(a(&["ocw-desktop", "--no-audio"]), audio::Backend::Null);
        assert_eq!(
            a(&["ocw-desktop", "--capture", "frames"]),
            audio::Backend::Null
        );
    }

    /// `OCW_AUDIO=off` (every test script, spec 11.4) is the same as
    /// `--no-audio`: test runs never reach a real speaker.
    #[test]
    fn ocw_audio_off_is_no_audio() {
        let a = |v: &[&str], env: Option<&str>| {
            Args::parse_from(v).audio_backend_with(ocw_core::audio_env::off_value(env))
        };
        assert_eq!(a(&["ocw-desktop"], Some("off")), audio::Backend::Null);
        assert_eq!(a(&["ocw-desktop"], Some("0")), audio::Backend::Null);
        assert_eq!(
            a(&["ocw-desktop", "--no-audio"], Some("on")),
            audio::Backend::Null
        );
        assert_eq!(a(&["ocw-desktop"], Some("on")), audio::Backend::Device);
        assert_eq!(a(&["ocw-desktop"], None), audio::Backend::Device);
    }

    /// `--frame-profile` and `--profile-off` turn the frame profile on and
    /// leave parts out (spec 14I); nothing is profiled without them.
    #[test]
    fn the_frame_profile_options() {
        use ocw_client::profile::Mode;
        let o = |v: &[&str]| profile_options(&Args::parse_from(v));
        assert_eq!(o(&["ocw-desktop"]).mode_in(false), Mode::Off);
        assert_eq!(
            o(&["ocw-desktop", "--frame-profile"]).mode_in(false),
            Mode::On
        );
        let sweep = o(&[
            "ocw-desktop",
            "--frame-profile",
            "sweep",
            "--profile-off",
            "plants,renderscale=0.5",
        ]);
        assert_eq!(sweep.mode_in(false), Mode::Sweep);
        assert_eq!(sweep.off.describe(), "plants, render scale 0.5");
        // The option takes no word that follows as its mode.
        let a = Args::parse_from(["ocw-desktop", "--frame-profile", "--vr-sim"]);
        assert_eq!(a.frame_profile.as_deref(), Some("on"));
        assert!(a.vr_sim);
        let a = Args::parse_from(["ocw-desktop", "--vr-sim", "--vr-sim-eye", "1440x1600"]);
        assert_eq!(a.vr_sim_eye, Some(UVec2::new(1440, 1600)));
        let eye =
            |s: &str| Args::try_parse_from(["ocw-desktop", "--vr-sim", "--vr-sim-eye", s]).is_err();
        assert!(eye("1440") && eye("0x100") && eye("9000x100"));
        for bad in [
            &["ocw-desktop", "--frame-profile", "fast"][..],
            &["ocw-desktop", "--profile-off", "clouds"],
        ] {
            assert!(Args::try_parse_from(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn ten_bots_by_default() {
        assert_eq!(Args::parse_from(["ocw-desktop"]).bots, 10);
        assert_eq!(Args::parse_from(["ocw-desktop", "--bots", "2"]).bots, 2);
    }

    #[test]
    fn free_ride_arguments() {
        let a = Args::parse_from([
            "ocw-desktop",
            "--world",
            "w.ocwpkg",
            "--free-ride",
            "--start",
            "-1200.5,5300",
        ]);
        assert!(a.free_ride);
        assert_eq!(a.start, Some((-1200.5, 5300.0)));
        // --free-ride needs a world package.
        assert!(Args::try_parse_from(["ocw-desktop", "--free-ride"]).is_err());
        // A cache id works as --world too; the trust flags exclude each other.
        let a = Args::parse_from(["ocw-desktop", "--world", "europe/liechtenstein@3"]);
        assert_eq!(a.world.as_deref(), Some("europe/liechtenstein@3"));
        assert!(
            Args::try_parse_from(["ocw-desktop", "--allow-unsigned", "--require-signed"]).is_err()
        );
        assert!(parse_xz("1;2").is_err());
    }

    #[test]
    fn workout_arguments() {
        let a = Args::parse_from(["ocw-desktop"]);
        assert_eq!((a.ftp, a.workout.clone()), (None, None));
        assert_eq!(workout::ftp_w(&a, None), 200.0);
        // The rider profile's FTP, unless --ftp is given.
        assert_eq!(workout::ftp_w(&a, Some(240)), 240.0);
        let a = Args::parse_from(["ocw-desktop", "--workout", "w.erg", "--ftp", "265"]);
        assert_eq!(a.workout, Some(PathBuf::from("w.erg")));
        assert_eq!(workout::ftp_w(&a, None), 265.0);
        assert_eq!(workout::ftp_w(&a, Some(240)), 265.0);
        assert!(Args::try_parse_from(["ocw-desktop", "--ftp", "5"]).is_err());
        assert!(Args::try_parse_from(["ocw-desktop", "--ftp", "lots"]).is_err());
    }

    #[test]
    fn version_shows_the_build_id() {
        let id = build_id();
        assert!(id.starts_with(env!("CARGO_PKG_VERSION")));
        assert_eq!(id.ends_with(" (debug)"), cfg!(debug_assertions));
        let err = Args::try_parse_from(["ocw-desktop", "--version"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayVersion);
        assert!(err.to_string().contains(id));
    }

    #[test]
    fn route_arguments() {
        // Test routes stay test routes, also with a world package.
        let a = Args::parse_from(["ocw-desktop", "--route", "loop"]);
        assert!(!a.graph_route() && ride::setup::test_route(a.route_name()).is_some());
        assert!(!a.world_alone());
        let a = Args::parse_from(["ocw-desktop", "--world", "w.ocwpkg", "--route", "hills"]);
        assert!(!a.graph_route());
        // A package route by name, or a GPX file: rides on the road graph.
        let a = Args::parse_from(["ocw-desktop", "--world", "w.ocwpkg", "--route", "Rheintal"]);
        assert!(a.graph_route());
        let a = Args::parse_from([
            "ocw-desktop",
            "--world",
            "w.ocwpkg",
            "--route-gpx",
            "ride.gpx",
        ]);
        assert!(a.graph_route());
        assert!(Args::try_parse_from(["ocw-desktop", "--route-gpx", "ride.gpx"]).is_err());
    }

    #[test]
    fn command_line_overrides_the_args_file() {
        let file = argsfile::split(
            "--world /var/tmp/ocw/w.ocwpkg --virtual --name Kiosk\n--cmd 'hud on' --at 2=a\n",
        )
        .unwrap();
        let argv = |v: &[&str]| v.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        let a = Args::parse_from(argsfile::merge(
            file.clone(),
            argv(&[
                "ocw-desktop",
                "--route-file",
                "r.route",
                "--name",
                "Alex",
                "--virtual",
                "--cmd",
                "teleport 3.3",
                "--at",
                "5=b",
            ]),
        ));
        // Single values: the command line wins; flags may repeat.
        assert_eq!(a.name, "Alex");
        assert_eq!(a.world.as_deref(), Some("/var/tmp/ocw/w.ocwpkg"));
        assert_eq!(a.route_file, Some(PathBuf::from("r.route")));
        assert!(a.virtual_trainer);
        // Repeatable options accumulate, the file's first.
        assert_eq!(a.commands, ["hud on", "teleport 3.3"]);
        assert_eq!(a.timed, [(2.0, "a".into()), (5.0, "b".into())]);
        let a = Args::parse_from(argsfile::merge(
            file,
            argv(&["ocw-desktop", "--world", "other.ocwpkg"]),
        ));
        assert_eq!(a.world.as_deref(), Some("other.ocwpkg"));
        assert_eq!(a.name, "Kiosk");
    }

    #[test]
    fn relaunch_test_option_parses() {
        // Regression: clap's type for the option must be the parser's.
        let args =
            Args::try_parse_from(["ocw-desktop", "--relaunch-test", "reset,exit:7"]).unwrap();
        assert_eq!(
            args.relaunch_test,
            Some(restart::TestSteps(vec![
                restart::TestStep::Reset,
                restart::TestStep::Exit(7)
            ]))
        );
        assert!(Args::try_parse_from(["ocw-desktop", "--relaunch-test", "fork"]).is_err());
    }

    /// `OCW_GPU_MEMORY` (spec 11.4.2 S9): wgpu's block sizes by name or
    /// as a range in MB; unset or anything else: the small blocks.
    #[test]
    fn gpu_memory_hints_read_the_environment_value() {
        use bevy::render::settings::MemoryHints as H;
        const MB: u64 = 1024 * 1024;
        let manual = |v| match gpu_memory_hints_of(Some(v)) {
            H::Manual {
                suballocated_device_memory_block_size: r,
            } => Some((r.start / MB, r.end / MB)),
            _ => None,
        };
        assert!(matches!(gpu_memory_hints_of(None), H::MemoryUsage));
        assert!(matches!(
            gpu_memory_hints_of(Some("performance")),
            H::Performance
        ));
        assert!(matches!(gpu_memory_hints_of(Some("usage")), H::MemoryUsage));
        assert_eq!(manual("16-64"), Some((16, 64)));
        assert_eq!(manual(" 8 - 8 "), Some((8, 8)));
        for bad in ["64-16", "0-8", "a-b", "lots"] {
            assert!(
                matches!(gpu_memory_hints_of(Some(bad)), H::MemoryUsage),
                "{bad}"
            );
        }
    }

    #[test]
    fn timed_commands_parse() {
        assert_eq!(
            parse_timed("4.5=rider.lean -15"),
            Ok((4.5, "rider.lean -15".to_string()))
        );
        assert!(parse_timed("rider.lean 15").is_err());
        assert!(parse_timed("-1=x").is_err());
        assert!(parse_timed("2=  ").is_err());
    }

    #[test]
    fn random_starts_spread_over_the_route() {
        let starts: Vec<f64> = (0..200)
            .map(|s| random_start_m(13_000.0, false, s))
            .collect();
        assert!(starts.iter().all(|&s| (0.0..=12_000.0).contains(&s)));
        // Neighbouring seeds land far apart; the whole route is used.
        assert!((starts[0] - starts[1]).abs() > 100.0);
        assert!(starts.iter().any(|&s| s < 2000.0) && starts.iter().any(|&s| s > 10_000.0));
        // Short open routes start at the beginning; loops anywhere.
        assert_eq!(random_start_m(800.0, false, 7), 0.0);
        assert!(random_start_m(800.0, true, 7) > 0.0);
    }
}
