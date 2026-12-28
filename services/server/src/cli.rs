//! The plain headless game server (`ocw-server`): its options ([`Args`])
//! and its game loop ([`run`]).
//!
//! Runs the authoritative session with test riders at the fixed tick rate and
//! logs their progress. With `--listen` it also accepts desktop clients over
//! QUIC (spec §6.2; `ocw-desktop --server ADDR`), with `--webtransport`
//! also the browser app over WebTransport (spec §14 Phase 10 B3), with
//! `--join-http` the join info (`/join.json`, spec 11.5 *Join info*). For a
//! LAN session, self-hosting and the multiplayer test (spec 11.4.1).
//!
//! **Extras ([`Extras`]):** the hosted public server (developed in a
//! separate private repository) is this game loop with more: sign-in
//! (an access token [`ocw_auth::Verifier`]), the hearts credits
//! ([`crate::Credits`]), the parts check ([`crate::Ownership`]), more
//! answers on the join port ([`crate::net::join_http::ExtraRoutes`]: the
//! status page) and an [`Observer`] of every tick (the public
//! statistics). Its binary flattens [`Args`] into its own options and
//! calls [`run`] with them.

use std::thread;
use std::time::{Duration, Instant};

use std::path::PathBuf;

use crate::net::{DEFAULT_PORT, NetServer, ServerIdentity, Transport, WebIdentity};
use crate::stats::{ServerReport, TickStats};
use crate::{Course, GameServer, ServerConfig};
use ocw_core::{SIM_DT, SIM_TICK_HZ, mps_to_kmh};
use ocw_world::Route;

// Inside this module the crate is `ocw_server` as for any user of it.
use crate as ocw_server;

/// What a hosted server adds to the plain one (see the module's docs);
/// the plain `ocw-server` runs with `Extras::default()`.
#[derive(Default)]
pub struct Extras {
    /// The access token check of the hello (spec 9.1).
    pub auth: Option<std::sync::Arc<ocw_auth::Verifier>>,
    /// Refuse riders without an account (needs `auth`).
    pub auth_required: bool,
    /// Where the rides of signed-in riders go when they end.
    pub credits: Option<ocw_server::Credits>,
    /// What signed-in riders own.
    pub ownership: Option<ocw_server::Ownership>,
    /// More answers on the `--join-http` port.
    pub routes: Option<std::sync::Arc<dyn ocw_server::net::join_http::ExtraRoutes>>,
    /// Sees every tick and the page data.
    pub observer: Option<Box<dyn Observer>>,
    /// Opens and closes rooms besides `main` (spec 6.2 *Rooms*: a hosted
    /// server's scheduled rides).
    pub rooms: Option<Box<dyn ocw_server::rooms::RoomControl>>,
    /// Kept alive while the server runs (runtimes, threads' handles).
    pub keep: Vec<Box<dyn std::any::Any + Send>>,
}

/// What a page about this server names (with `--listen`): set at the
/// start, after a world switch and after a certificate renewal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    /// The desktop app's join link (`ocw://HOST?cert=…&world=…`; the
    /// public host of `--voice-public-host` when given).
    pub desktop_link: String,
    /// The world ridden.
    pub world: JoinWorld,
    /// The server's version.
    pub version: String,
    /// The server's own commit (the apps' build source: short sha, `-dirty`
    /// with uncommitted changes; empty without one): `commit` in
    /// `stats.json`, next to the version on `/status`.
    pub commit: String,
    /// `--build-info` / `OCW_BUILD_INFO` (a hosting's bundle id; empty:
    /// none): `build` in `stats.json`, on `/status`.
    pub build: String,
}

/// The build info text: `--build-info` wins over `OCW_BUILD_INFO`; blank
/// is none.
pub fn resolve_build_info(arg: Option<&str>, env: Option<&str>) -> String {
    arg.filter(|s| !s.trim().is_empty())
        .or(env)
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

/// Sees the game loop (a hosted server's statistics and status page).
pub trait Observer: Send {
    /// The page data changed (only with `--listen`).
    fn page(&mut self, _page: &Page) {}
    /// After every tick: how long its work took and the world ridden.
    fn tick(&mut self, _server: &GameServer, _took: Duration, _world: &JoinWorld) {}
    /// Once a second: the rooms besides `main` (spec 6.2 *Rooms*).
    fn rooms(&mut self, _rooms: &[ocw_server::rooms::RoomStatus]) {}
    /// The session ends (after the last tick).
    fn finish(&mut self) {}
}

/// The log of a server binary: `RUST_LOG`, else `info`.
pub fn init_tracing() {
    use tracing_subscriber::prelude::*;
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with(tracing_subscriber::fmt::layer())
        .with(ocw_diagnostics::LogLayer)
        .init();
}

fn parse_bot_power(s: &str) -> Result<(f64, f64), String> {
    ocw_server::botpower::BotPower::parse_range(s)
        .ok_or_else(|| format!("'{s}': expected MIN-MAX in watts, e.g. 50-400"))
}

fn parse_bot_spread(s: &str) -> Result<ocw_server::botpower::BotSpread, String> {
    ocw_server::botpower::BotSpread::parse(s)
        .ok_or_else(|| format!("'{s}': expected random or even"))
}

/// `--silence-timeout`: seconds (fractions allowed, `0`: off).
fn parse_silence_timeout(s: &str) -> Result<f64, String> {
    s.trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0 && *v <= 86_400.0)
        .ok_or_else(|| format!("not a number of seconds from 0 to 86400: {s:?}"))
}

/// The silence rule's timeout of `--silence-timeout` (`None`: off).
pub fn silence_timeout(secs: f64) -> Option<Duration> {
    (secs > 0.0).then(|| Duration::from_secs_f64(secs))
}

fn parse_time_control(s: &str) -> Result<ocw_server::ClockAccess, String> {
    match s {
        "host" => Ok(ocw_server::ClockAccess::Host),
        "anyone" => Ok(ocw_server::ClockAccess::Anyone),
        "nobody" => Ok(ocw_server::ClockAccess::Nobody),
        _ => Err("host, anyone or nobody".into()),
    }
}

fn parse_weather(s: &str) -> Result<String, String> {
    if s == "real" {
        return Ok(s.to_owned());
    }
    ocw_weather::presets::preset(s)
        .map(|_| s.to_owned())
        .ok_or_else(|| {
            let names: Vec<&str> = ocw_weather::presets::PRESETS.iter().map(|p| p.0).collect();
            format!("real or one of {}", names.join(", "))
        })
}

fn parse_provider(s: &str) -> Result<ocw_weather::real::Choice, String> {
    ocw_weather::real::Choice::parse(s).ok_or_else(|| {
        let ids: Vec<&str> = ocw_weather::real::Choice::ALL
            .iter()
            .map(|c| c.id())
            .collect();
        format!("one of {}", ids.join(", "))
    })
}

/// A voice URL as LiveKit clients take it: `ws://` or `wss://` and a host.
fn parse_voice_url(s: &str) -> Result<String, String> {
    let rest = s
        .strip_prefix("wss://")
        .or_else(|| s.strip_prefix("ws://"))
        .ok_or("a ws:// or wss:// URL")?;
    if rest.is_empty() || rest.starts_with('/') || rest.contains(char::is_whitespace) {
        return Err("a ws:// or wss:// URL with a host".into());
    }
    Ok(s.trim_end_matches('/').to_owned())
}

/// The plain server's options (`ocw-server --help`); a hosted server's
/// binary flattens them into its own (`#[command(flatten)]`).
#[derive(clap::Parser, Debug, Clone)]
#[command(version, about = "Open Cycling World headless game server")]
pub struct Args {
    /// Allow a local recorder to attach in this private directory (off by default).
    #[arg(long, value_name = "DIR")]
    pub diagnostics: Option<PathBuf>,
    /// Number of server-side test riders.
    #[arg(long, default_value_t = 10)]
    pub bots: u32,
    /// Stop after this many seconds of simulated time (0 = run until killed).
    #[arg(long, default_value_t = 0.0)]
    pub seconds: f64,
    /// Simulate as fast as possible instead of in real time.
    #[arg(long)]
    pub fast: bool,
    /// Test runs (spec §2.11): the ride photographer's 20 minutes between
    /// photos pass this many times faster (as `ocw-desktop
    /// --photo-time-scale`), so the server relays the riders' faster shots.
    #[arg(long, value_name = "FACTOR", default_value_t = 1.0, hide = true)]
    pub photo_time_scale: f64,
    /// Allow echo bots (the voice echo test, spec 7 *Echo bot*): every rider
    /// whose echo test is on gets an own Echo rider beside them, seen and
    /// heard only by them. On by default; `--echo-bot false` turns it off
    /// (the clients then say "this server has no echo test"). Nobody gets
    /// one without asking.
    #[arg(
        long,
        value_name = "BOOL",
        default_value_t = true,
        num_args = 0..=1,
        default_missing_value = "true",
        action = clap::ArgAction::Set
    )]
    pub echo_bot: bool,
    /// Tests only: accept the clients' dev commands (`teleport` …), so a
    /// test can place riders near and far (the voice range tests, spec
    /// §7.1.7 Q6). Never on a public server.
    #[arg(long, hide = true)]
    pub dev_commands: bool,
    /// Who may change the world clock with the time machine (spec §14
    /// Phase 9, 9D): the host (the rider connected longest), anyone, or
    /// nobody (the clock stays real time).
    #[arg(long, default_value = "host", value_parser = parse_time_control)]
    pub time_control: ocw_server::ClockAccess,
    /// Who may switch the session to another world package from the World
    /// menu (spec §3.2.1): the host, anyone, or nobody. The server rides
    /// only packages it finds itself (its cache and the files next to
    /// --world); everyone joins again on the new world.
    #[arg(long, default_value = "host", value_parser = parse_time_control)]
    pub world_control: ocw_server::ClockAccess,
    /// Who may enter god mode and fly over the world as a unicorn (spec
    /// §14 Phase 13A): the host, anyone, or nobody (an organizer's
    /// session). Never during a running event.
    #[arg(long, default_value = "host", value_parser = parse_time_control)]
    pub god_control: ocw_server::ClockAccess,
    /// Rider collisions (spec §14 Phase 12, on by default): soft bumps and
    /// crashes; group rides soft bumps only.
    #[arg(long, default_value = "on", value_parser = ["on", "off"])]
    pub collisions: String,
    /// Chaotic bots that sometimes make mistakes (Phase 12 Q3).
    #[arg(long)]
    pub chaotic_bots: bool,
    /// The range of the bots' average power in watts, `MIN-MAX` (0 - 1500;
    /// reversed ends are swapped): each bot rides around its own average
    /// inside it (spec 14 Phase 12 *Bots' power range*).
    #[arg(long, value_name = "MIN-MAX", default_value = "50-400", value_parser = parse_bot_power)]
    pub bot_power: (f64, f64),
    /// How the bots' averages are spread over `--bot-power`: `random`
    /// (each bot drawn at random, seeded) or `even` (evenly from the lowest
    /// to the highest).
    #[arg(long, default_value = "random", value_parser = parse_bot_spread)]
    pub bot_spread: ocw_server::botpower::BotSpread,
    /// Damage (spec §14 Phase 12E, off by default, Q1): hits take off the
    /// riders' condition and damage their bikes; only with collisions on.
    #[arg(long, default_value = "off", value_parser = ["on", "off"])]
    pub damage: String,
    /// Who may change the collision rules (host, anyone, nobody).
    #[arg(long, default_value = "host", value_parser = parse_time_control)]
    pub collision_control: ocw_server::ClockAccess,
    /// Who may change the weather (spec §14 Phase 9, S4, Q2): the host,
    /// anyone, or nobody (the weather stays as started).
    #[arg(long, default_value = "host", value_parser = parse_time_control)]
    pub weather_control: ocw_server::ClockAccess,
    /// The session's road traffic (spec 14 Phase 18, 18A; nothing drives
    /// yet): off, light, normal, busy or lunatic.
    #[arg(long, default_value = "off", value_parser = ocw_server::traffic::parse_level)]
    pub traffic: ocw_core::traffic::RoadTraffic,
    /// How drivers behave around riders (Q8): polite, mostly_polite,
    /// some_realism.
    #[arg(long, default_value = "polite", value_parser = ocw_server::traffic::parse_manners)]
    pub driver_manners: ocw_core::traffic::DriverManners,
    /// Who may change the road traffic (Q2): the host, anyone, or nobody
    /// (it stays as started).
    #[arg(long, default_value = "host", value_parser = parse_time_control)]
    pub traffic_control: ocw_server::ClockAccess,
    /// Whether the weather affects the physics (spec §14 Phase 9, S6, Q4:
    /// wind, air density, wet roads; on by default, events follow their
    /// organiser's rule). The host changes it like the weather.
    #[arg(long, default_value = "on", value_parser = ["on", "off"])]
    pub weather_physics: String,
    /// The weather the session starts with: a preset (`clear`, `rain`,
    /// `thunderstorm`, `heavy-snow`, `fog` …; ocw_weather::presets) or
    /// `real` (spec §14 Phase 9, S7: from the providers for the place of
    /// the session and the world clock's moment).
    #[arg(long, value_name = "PRESET|real", value_parser = parse_weather)]
    pub weather: Option<String>,
    /// The real weather's data source: automatic (the regional network –
    /// MeteoSwiss in Switzerland and Liechtenstein, DWD in Germany –, then
    /// MET Norway, then Open-Meteo), meteoswiss, dwd, metno or open-meteo.
    /// OCW_WEATHER_USER_AGENT names the requests' User-Agent (default: the
    /// product, no personal data); OCW_WEATHER_OFFLINE=1 makes none.
    #[arg(long, value_name = "SOURCE", default_value = "automatic", value_parser = parse_provider)]
    pub weather_provider: ocw_weather::real::Choice,
    /// Free ride on the road graph of this world package (version 2,
    /// from `world-builder package`; a path or a cache id) instead of the
    /// test loop. Verified on load (spec §4.7).
    #[arg(long, value_name = "PATH|ID")]
    pub world: Option<String>,
    /// Accept cached world packages that are not signed by a trusted key.
    #[arg(long)]
    pub allow_unsigned: bool,
    /// Also trust this root public key file (repeatable).
    #[arg(long, value_name = "FILE")]
    pub trust_root: Vec<PathBuf>,
    /// Trust this user key (spec §4.7 *User keys*: a rider's own key that
    /// signs their unofficial worlds) – its 64 hex digits, its .pub.json
    /// file, or a package signed with it (repeatable). The keys in this
    /// account's <data dir>/ocw/trusted-keys.json are trusted too. Riders
    /// never make the server trust a key.
    #[arg(long, value_name = "KEY|FILE")]
    pub trust_key: Vec<String>,
    /// Seed of the free-ride start point: one start place for every rider
    /// of the session (spec 6.1 *One start place*), on a proper road of
    /// the world (never a service road or track); the same after every
    /// server start.
    #[arg(long, default_value_t = 1)]
    pub seed: u64,
    /// The free ride's start place instead: the road nearest this point of
    /// the --world package (local metres east, south of its origin, as
    /// `ocw-desktop --start` and this log's x=, z=). Every rider starts there
    /// in the start formation; a host's world switch rides the new world's
    /// own start (--seed).
    #[arg(long, value_name = "X,Z", value_parser = parse_xz, allow_hyphen_values = true,
          requires = "world", conflicts_with = "route")]
    pub start: Option<(f64, f64)>,
    /// Ride this route of the world package (`world-builder gpx` / `route
    /// --world`) instead of a free ride.
    #[arg(long, value_name = "NAME", requires = "world")]
    pub route: Option<String>,
    /// Ride the world package alone, without the installed neighbouring
    /// packages its roads continue into (spec §2.2.2).
    #[arg(long, requires = "world")]
    pub no_neighbours: bool,
    /// Test route without --world: loop (gentle) or hills (steep). Clients
    /// must ride the same one (`ocw-desktop --route loop|hills`).
    #[arg(long, default_value = "loop", value_parser = ["loop", "hills"], conflicts_with = "world")]
    pub test_route: String,
    /// Ride a route file from `world-builder route` (`ocw-route 1`)
    /// instead of a test route. Clients ride the same file
    /// (`ocw-desktop --route-file`, `ocw-bot --route-file`). A bare name
    /// that is not in the working folder is looked for in the OCW
    /// folder's `Routes/` (spec 3.2.4a, the same folder as the game's).
    #[arg(long, value_name = "PATH", conflicts_with_all = ["world", "test_route"])]
    pub route_file: Option<PathBuf>,
    /// Write the session's statistics (tick timing, who joined and left)
    /// as JSON to this file at the end (`ocw_server::stats::ServerReport`).
    #[arg(long, value_name = "PATH")]
    pub stats_file: Option<PathBuf>,
    /// Accept desktop clients over QUIC on this UDP address (default
    /// 0.0.0.0:47800 when given without a value). Runs until Ctrl-C unless
    /// --seconds is set.
    #[arg(long, value_name = "ADDR", num_args = 0..=1,
          default_missing_value = DEFAULT_LISTEN)]
    pub listen: Option<std::net::SocketAddr>,
    /// Keep the self-signed TLS certificate in this directory (cert.der,
    /// key.der), so its fingerprint stays the same across restarts.
    /// Default: a new certificate at every start.
    #[arg(long, value_name = "DIR", requires = "listen")]
    pub tls_dir: Option<PathBuf>,
    /// Drop a rider whose connection sent no message – no sensor input,
    /// no steering, no heartbeat – for this many seconds, and close the
    /// connection, whatever the transport's keep-alives do (spec 6.2
    /// *Silent riders*: a browser keeps a dead page's session alive).
    /// Default 30 (the QUIC idle timeout, so a network drop is ridden out
    /// as long as before); 0: off. Live clients send a heartbeat every
    /// 5 s when they have nothing else to send.
    #[arg(long, value_name = "SECONDS", default_value = "30", value_parser = parse_silence_timeout)]
    pub silence_timeout: f64,
    /// Also accept the browser app over WebTransport (HTTP/3) on this UDP
    /// address (default 0.0.0.0:47801 when given without a value), in the
    /// same session (spec §14 Phase 10 B3). Its certificate is valid for
    /// 13 days (browsers take it by hash, `cert-hash`), kept in --tls-dir
    /// and renewed two days before it ends.
    #[arg(long, value_name = "ADDR", num_args = 0..=1,
          default_missing_value = DEFAULT_WEBTRANSPORT, requires = "listen")]
    pub webtransport: Option<std::net::SocketAddr>,
    /// Write the WebTransport endpoint's URL and certificate hash as JSON
    /// to this file (and again after a renewal), for scripts and pages.
    #[arg(long, value_name = "PATH", requires = "webtransport")]
    pub web_info_file: Option<PathBuf>,
    /// Answer `GET /join.json` on this TCP address (spec 11.5 *Join
    /// info*): the public WebTransport URL with the current certificate
    /// hashes (and the next one a day before a renewal), the voice URL and
    /// the world, for pages that learn them at runtime (the public preview).
    /// Other requests are passed on to --join-upstream (one TLS port of a
    /// proxy in front then serves both the join info and the voice
    /// server's signalling).
    #[arg(long, value_name = "ADDR", requires = "webtransport")]
    pub join_http: Option<std::net::SocketAddr>,
    /// Where --join-http passes other requests (default: the bundled voice
    /// server's signalling port on 127.0.0.1); `none`: answer 404.
    #[arg(long, value_name = "ADDR|none", requires = "join_http")]
    pub join_upstream: Option<String>,
    /// LiveKit server for voice chat (spec §7), e.g. ws://127.0.0.1:7880;
    /// default: $OCW_LIVEKIT_URL. Voice is off without it.
    #[arg(long, value_name = "URL")]
    pub livekit_url: Option<String>,
    /// LiveKit API key; default: $OCW_LIVEKIT_API_KEY. The secret is read
    /// only from $OCW_LIVEKIT_API_SECRET.
    #[arg(long, value_name = "KEY")]
    pub livekit_api_key: Option<String>,
    /// Voice chat (spec §7.1): `auto` starts the bundled LiveKit server
    /// (`livekit-server`) beside a server that others join (--listen),
    /// unless --livekit-url / $OCW_LIVEKIT_URL name one; `off`: no voice.
    #[arg(long, default_value = "auto", value_parser = ["auto", "off"])]
    pub voice: String,
    /// The voice server binary to start (default: livekit-server next to
    /// this executable, then on PATH).
    #[arg(long, value_name = "PATH")]
    pub voice_server: Option<PathBuf>,
    /// The bundled voice server's ports: signalling (TCP), ICE over TCP,
    /// media (one UDP port).
    #[arg(long, value_name = "SIGNAL,TCP,UDP", default_value = "7880,7881,7882",
          value_parser = ocw_server::voice::launcher::VoicePorts::parse)]
    pub voice_ports: ocw_server::voice::launcher::VoicePorts,
    /// A text for the status page and `stats.json` (`build`): what this
    /// server was built or deployed from, e.g. a hosting's bundle id.
    /// Example: `--build-info bundle-2026-12-21-1` (default: the
    /// `OCW_BUILD_INFO` environment variable, else none; the option wins).
    #[arg(long, value_name = "TEXT")]
    pub build_info: Option<String>,
    /// The host riders from the internet reach this server on (the join
    /// link's host, a name or an address): the bundled voice server
    /// announces its address for media, and their grants name it. Without
    /// it the voice server asks a STUN server for the public address.
    #[arg(long, value_name = "HOST")]
    pub voice_public_host: Option<String>,
    /// The voice URL riders from the internet get, whole, instead of
    /// ws://HOST:SIGNAL (spec 11.5): `wss://NAME` when TLS in front of the
    /// signalling port forwards to it (a hosting's proxy, the deploy server's on 443),
    /// so browser pages served over https:// can connect. Riders on this
    /// machine and the LAN keep ws://.
    #[arg(long, value_name = "URL", requires = "listen", value_parser = parse_voice_url)]
    pub voice_public_url: Option<String>,
    /// Where clients download the ridden world's signed manifest
    /// (`world_manifest` in `/join.json` and in each room's entry of
    /// `rooms[]`, spec 4.7.1 W1): `https://HOST:PORT/ride/worlds/<id>/<version>/manifest.json`.
    /// `<id>` (the package's manifest id, e.g. `europe/spain/tenerife`) and
    /// `<version>` are replaced per world, so rooms riding other worlds get
    /// their own URL. Without a placeholder the URL names one world's
    /// manifest and is given only for the main room. Absent: no field.
    #[arg(long, value_name = "URL", value_parser = parse_manifest_url)]
    pub world_manifest_url: Option<String>,
    /// Where clients find the earth folder this server rides (spec 4.7.5
    /// *E4d – built*): its `root.json`'s URL
    /// (`https://ocw-files.newk.it/worlds/earth/root.json`), named as
    /// `earth_root` in `/join.json` beside `earth_version` and
    /// `earth_root_sha256`. Absent: the clients' default,
    /// `<origin of the join info>/worlds/earth/root.json` (the files site
    /// serves the earth beside the grids, `worlds/grid/`).
    #[arg(long, value_name = "URL", value_parser = parse_earth_root_url)]
    pub earth_root_url: Option<String>,
    /// Open the router's ports automatically while running (UPnP-IGD,
    /// spec §7.1.7 Q4): the game's UDP port (and WebTransport's) and the
    /// bundled voice server's TCP / UDP ports, removed again at the end.
    /// The router's public address then names the join link and the voice
    /// server's media address (unless --voice-public-host is given). Off
    /// by default for the headless server.
    #[arg(long, requires = "listen")]
    pub upnp: bool,
    /// Send QUIC packets one by one, without UDP segmentation offload
    /// (GSO): for hosts whose UDP path drops batched packets (spec 11.5:
    /// on such a host most handshakes got no answer with it).
    #[arg(long, requires = "listen")]
    pub no_gso: bool,
    /// Keep QUIC packets at 1200 bytes (no path MTU discovery): for hosts
    /// whose UDP path loses larger packets (spec 11.5: there the replies on
    /// the reliable stream were lost once the size was raised).
    #[arg(long, requires = "listen")]
    pub no_mtu_discovery: bool,
    /// Run a room besides `main` (spec 6.2 *Rooms*): `ID=WORLD` or
    /// `ID=WORLD#ROUTE`, with the world as --world takes it and the other
    /// settings of this server (repeatable). Clients join it with the
    /// room in their Hello (`room=ID` in a join link, `/join.json?room=ID`).
    #[arg(long, value_name = "ID=WORLD[#ROUTE]", value_parser = ocw_server::rooms::RoomSpec::parse_option)]
    pub room: Vec<ocw_server::rooms::RoomSpec>,
    /// The most rooms besides `main` at once (spec 6.2 *Rooms*).
    #[arg(long, default_value_t = ocw_server::rooms::DEFAULT_MAX_ROOMS)]
    pub max_rooms: usize,
    /// The most riders in each room at once, `main` too (default: no
    /// limit). A full room refuses new riders – one who comes back after a
    /// lost connection still gets in – and the join info says it is full,
    /// so the apps offer to ride alone (spec 3.2.1 *Riding with others at
    /// a place*).
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=10_000))]
    pub max_riders: Option<u32>,
}

const DEFAULT_LISTEN: &str = "0.0.0.0:47800";
const DEFAULT_WEBTRANSPORT: &str = "0.0.0.0:47801";

/// How world packages are loaded and verified (spec §4.7).
fn load_options(args: &Args) -> Result<ocw_worldstore::LoadOptions, String> {
    let user_keys = args
        .trust_key
        .iter()
        .map(|k| ocw_worldstore::userkeys::read_key(k).map_err(|e| format!("--trust-key {k}: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    let trust = ocw_worldstore::trust::TrustConfig {
        root_files: args.trust_root.clone(),
        user_keys,
        // Load once is a rider's answer in an app, never the server's.
        session_keys: false,
        ..ocw_worldstore::trust::TrustConfig::for_build()
    }
    .trust_store()?;
    Ok(ocw_worldstore::LoadOptions {
        allow_unsigned: args.allow_unsigned,
        ..ocw_worldstore::LoadOptions::new(
            trust,
            ocw_worldstore::WorldCache::new(ocw_worldstore::WorldCache::default_root()),
        )
    })
}

/// Free ride on a world package's road graph (a path or a cached id, its
/// signature checked), from a seeded random start, or along one of its routes.
fn free_ride(
    args: &Args,
    spec: &str,
) -> (
    Course,
    ocw_world::geo::Projection,
    ocw_protocol::v1::WorldChange,
) {
    let fail = |e: String| -> ! {
        eprintln!("{spec}: {e}");
        std::process::exit(1);
    };
    let opts = load_options(args).unwrap_or_else(|e| fail(e));
    // The start place before the load (spec 4.7.5 E2 part 2): a grid zone
    // opens only the graph blocks around it.
    let route = match args.route.as_deref() {
        Some(name) => ocw_server::worlds::CourseRoute::Package(name),
        None => ocw_server::worlds::CourseRoute::Free,
    };
    if args.start.is_some() && args.route.is_some() {
        fail("--start needs a free ride (a route starts at its own start)".into());
    }
    let (course, change, origin) = ocw_server::worlds::load_course_from(
        spec,
        route,
        &opts,
        !args.no_neighbours,
        args.seed,
        !ocw_server::worlds::grid_full_load(),
        args.start
            .map(|(x, z)| ocw_server::worlds::StartPlace::Local(x, z)),
    )
    .unwrap_or_else(|e| fail(e));
    if let Some(line) = ocw_server::worlds::start_line(&course) {
        tracing::info!(start = %line, "everyone starts here");
    }
    (course, origin, change)
}

/// What the join link names of `--route`: a route file of the host's by
/// its route's name (spec 2.7 *GPX routes for hosted rides*: never a path
/// on this computer), else the name as given.
fn link_route_name(route: &str) -> String {
    let path = std::path::Path::new(route);
    if path.is_file()
        && let Ok(text) = std::fs::read_to_string(path)
        && let Ok((r, _)) = ocw_world::GraphRoute::parse(&text)
    {
        return r.name;
    }
    route.to_owned()
}

/// `X,Z` in local metres (`--start`).
fn parse_xz(s: &str) -> Result<(f64, f64), String> {
    let (x, z) = s.split_once(',').ok_or("expected X,Z")?;
    let p = |v: &str| v.trim().parse::<f64>().map_err(|e| format!("{v}: {e}"));
    Ok((p(x)?, p(z)?))
}

/// The worlds this server may switch to: the cache and the packages next
/// to --world (spec §3.2.1).
fn catalog(
    args: &Args,
    opts: &ocw_worldstore::LoadOptions,
) -> Vec<ocw_worldstore::discover::WorldEntry> {
    let d = ocw_worldstore::discover::Discovery {
        cache: opts.cache.clone(),
        given: args.world.clone(),
        dirs: Vec::new(),
        trust: opts.trust.clone(),
        now_unix_s: opts.now_unix_s,
        allow_unsigned: opts.allow_unsigned,
        require_signed: opts.require_signed,
    };
    ocw_worldstore::discover::discover(&d, &mut Default::default())
}

/// The result of loading a world for a switch.
type Loaded = Result<
    (
        Course,
        ocw_protocol::v1::WorldChange,
        ocw_world::geo::Projection,
    ),
    String,
>;

/// How often the game loop logs the process's memory (spec 11.5 *Memory*).
const MEMORY_LOG_EVERY: Duration = Duration::from_secs(300);

/// (RSS, peak RSS) in MB from the text of `/proc/self/status` (Linux).
fn rss_mb(status: &str) -> Option<(u64, u64)> {
    let kb = |key: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
    };
    Some((kb("VmRSS:")? / 1024, kb("VmHWM:")? / 1024))
}

/// The world package the session rides (`--world` or the last switch):
/// a switch to the same package keeps its road network.
#[derive(Clone)]
struct Ridden {
    change: ocw_protocol::v1::WorldChange,
    origin: ocw_world::geo::Projection,
}

/// A world switch being loaded on its own thread (the session goes on).
type WorldLoad = (ocw_server::WorldSwitch, std::sync::mpsc::Receiver<Loaded>);

/// Takes the host's world switch (checked by the game server) and starts
/// loading it; applies a finished load. Failures go to the asker.
fn pump_world_switch(
    args: &Args,
    server: &mut GameServer,
    mut net: Option<&mut NetServer>,
    loading: &mut Option<WorldLoad>,
    ridden: &mut Option<Ridden>,
) -> Option<ocw_protocol::v1::WorldChange> {
    let mut tell = |conns: &[ocw_server::ConnectionId], bytes: &[u8]| {
        if let Some(n) = net.as_deref_mut() {
            n.send_to(conns, bytes);
        }
    };
    if loading.is_none()
        && let Some(req) = server.take_world_switch()
    {
        let started = load_options(args).and_then(|opts| {
            let entries = catalog(args, &opts);
            let entry = ocw_server::worlds::resolve(&entries, &req.world)?;
            let spec = entry.spec.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            let route = req.route.clone();
            let edges = req.route_edges.clone();
            // A free ride from the host's picked point (spec 3.2.1 *Start
            // point on the globe*): the road nearest it.
            let start = req.start;
            let (neighbours, seed) = (!args.no_neighbours, args.seed);
            // The package the session rides already (a free ride on the
            // same file, byte for byte): its road network is used again
            // instead of a second copy (spec 11.5 *Memory*).
            let again = match (ridden.as_ref(), server.session().network(), &entry.path) {
                (Some(r), Some(net), Some(path)) if route.is_none() && r.change.route.is_empty() => {
                    Some((net.clone(), r.clone(), path.clone()))
                }
                _ => None,
            };
            tracing::info!(%spec, ?route, by = %req.by, "loading world for the switch");
            thread::Builder::new()
                .name("ocw-world-load".into())
                .spawn(move || {
                    if let Some((net, r, path)) = again
                        && ocw_server::worlds::same_file(&path, &r.change.content_sha256)
                    {
                        tracing::info!(world = %r.change.package_id, "the switch keeps the world's road network (same package)");
                        let course = ocw_server::worlds::free_ride_on(net, seed)
                            .and_then(|c| match start {
                                Some(at) => ocw_server::worlds::with_start(c, at),
                                None => Ok(c),
                            });
                        let _ = tx.send(course.map(|c| (c, r.change, r.origin)));
                        return;
                    }
                    // A route the host's app sent as an edge list (spec
                    // 2.7 Q2 (a)): checked against the package, nothing
                    // fetched.
                    let which = match (&edges, route.as_deref()) {
                        (Some(e), _) => ocw_server::worlds::CourseRoute::Edges(e),
                        (None, Some(name)) => ocw_server::worlds::CourseRoute::Package(name),
                        (None, None) => ocw_server::worlds::CourseRoute::Free,
                    };
                    // A free ride's picked point before the load (spec
                    // 4.7.5 E2 part 2): only the blocks around it are read.
                    let r = ocw_server::worlds::load_course_from(
                        &spec,
                        which,
                        &opts,
                        neighbours,
                        seed,
                        !ocw_server::worlds::grid_full_load(),
                        start.map(|(x, z)| ocw_server::worlds::StartPlace::Local(x, z)),
                    );
                    let _ = tx.send(r);
                })
                .map_err(|e| e.to_string())?;
            Ok(rx)
        });
        match started {
            Ok(rx) => *loading = Some((req, rx)),
            Err(e) => {
                tracing::warn!(world = %req.world, %e, "world switch refused");
                tell(&[req.conn], &ocw_server::result_message(false, e));
            }
        }
    }
    let (req, rx) = loading.as_ref()?;
    let result = match rx.try_recv() {
        Ok(r) => r,
        Err(std::sync::mpsc::TryRecvError::Empty) => return None,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("the loading thread ended".into()),
    };
    let mut switched = None;
    match result {
        Ok((course, mut change, origin)) => {
            change.by.clone_from(&req.by);
            switched = Some(change.clone());
            *ridden = Some(Ridden {
                change: change.clone(),
                origin,
            });
            let (conns, bytes) = server.switch_world(course, change);
            server.set_geo_projection(Some(origin));
            tell(&conns, &bytes);
        }
        Err(e) => {
            tracing::warn!(world = %req.world, %e, "world switch failed");
            tell(
                &[req.conn],
                &ocw_server::result_message(false, format!("{}: {e}", req.world)),
            );
        }
    }
    *loading = None;
    switched
}

/// A room besides `main` that riders may join (spec 6.2 *Rooms*).
struct Room {
    spec: ocw_server::rooms::RoomSpec,
    server: GameServer,
    world: JoinWorld,
    /// Its ticks' work since the last second.
    took: Duration,
}

/// A room that did not open, and why (spec 6.2 Q3: `failed` in the
/// status until it is closed or asked for again).
type RoomFailure = (ocw_server::rooms::RoomSpec, String);

/// A room whose world is being loaded on its own thread.
type RoomLoad = (
    ocw_server::rooms::RoomSpec,
    std::sync::mpsc::Receiver<Loaded>,
);

/// The games of all rooms, for the network.
struct RoomSet<'a> {
    main: &'a mut GameServer,
    rooms: &'a mut [Room],
}

impl ocw_server::net::Games for RoomSet<'_> {
    fn game(&mut self, room: &str) -> Option<&mut GameServer> {
        if room == ocw_server::MAIN_ROOM {
            return Some(self.main);
        }
        self.rooms
            .iter_mut()
            .find(|r| r.spec.id == room)
            .map(|r| &mut r.server)
    }
}

/// The rooms besides `main` now: the open ones, then those loading, then
/// those that failed to open (spec 6.2 Q3).
fn room_statuses(
    rooms: &[Room],
    loads: &[RoomLoad],
    failed: &[RoomFailure],
) -> Vec<ocw_server::rooms::RoomStatus> {
    use ocw_server::rooms::{RoomState, RoomStatus};
    rooms
        .iter()
        .map(|r| RoomStatus {
            spec: r.spec.clone(),
            state: RoomState::Open,
            world: Some(r.world.clone()),
            riders: r.server.connections().count(),
            mean_tick: r.took / SIM_TICK_HZ,
            event: r.server.scheduled_event_status(),
            error: None,
        })
        .chain(loads.iter().map(|(spec, _)| {
            RoomStatus {
                spec: spec.clone(),
                state: RoomState::Loading,
                world: None,
                riders: 0,
                mean_tick: Duration::ZERO,
                event: spec
                    .event
                    .as_ref()
                    .map(|e| ocw_server::rooms::RoomEventStatus::scheduled(e.start_unix_s)),
                error: None,
            }
        }))
        .chain(failed.iter().map(|(spec, why)| RoomStatus {
            spec: spec.clone(),
            state: RoomState::Failed,
            world: None,
            riders: 0,
            mean_tick: Duration::ZERO,
            event: None,
            error: Some(why.clone()),
        }))
        .collect()
}

/// The rooms the riders' join info lists: never a failed one (spec 6.2
/// Q3: only the hosting service's status shows it).
fn join_rooms_of(
    args: &Args,
    statuses: &[ocw_server::rooms::RoomStatus],
) -> Vec<ocw_server::net::JoinRoom> {
    statuses
        .iter()
        .filter(|s| s.state != ocw_server::rooms::RoomState::Failed)
        .map(|s| join_room(args, s))
        .collect()
}

/// Notes a room that did not open (spec 6.2 Q3): in the log and as
/// `failed` with the reason.
fn room_failed(failed: &mut Vec<RoomFailure>, spec: ocw_server::rooms::RoomSpec, why: String) {
    tracing::warn!(room = %spec.id, %why, "room not opened");
    failed.retain(|(s, _)| s.id != spec.id);
    failed.push((spec, why));
}

/// A room as the main join info lists it.
fn join_room(args: &Args, s: &ocw_server::rooms::RoomStatus) -> ocw_server::net::JoinRoom {
    ocw_server::net::JoinRoom {
        world_manifest: s
            .world
            .as_ref()
            .and_then(|w| manifest_url(args.world_manifest_url.as_deref(), w, true)),
        id: s.spec.id.clone(),
        title: s.spec.title.clone(),
        world: s.world.as_ref().and_then(|w| w.id.clone()),
        world_version: s.world.as_ref().and_then(|w| w.version),
        world_grid_version: s
            .world
            .as_ref()
            .filter(|w| w.earth.is_none())
            .and_then(|w| w.grid_version.clone()),
        earth_version: s
            .world
            .as_ref()
            .and_then(|w| w.earth.as_ref().map(|e| e.0.clone())),
        earth_root_sha256: s
            .world
            .as_ref()
            .and_then(|w| w.earth.as_ref().map(|e| e.1.clone())),
        // A route text names its route once the world loaded.
        route: s
            .spec
            .route
            .clone()
            .or_else(|| s.world.as_ref().and_then(|w| w.route.clone())),
        starts_at_unix_s: s.spec.starts_at(),
        // The place its riders start (spec 4.7.5 E6): the loaded room's,
        // else the place it names.
        start: s.world.as_ref().and_then(|w| w.place.clone()).or_else(|| {
            s.spec
                .start
                .as_ref()
                .map(|p| ocw_server::net::JoinStart::new(p.lat, p.lon, p.name.clone()))
        }),
        state: s.state.word().to_owned(),
        riders: s.riders,
        full: is_full(args, s.riders),
        // A free ride on the globe (its start is a place there), as
        // `GameServer::starts_at_place` says for the room itself.
        any_start: s
            .world
            .as_ref()
            .is_some_and(|w| w.place.is_some() && w.route.is_none()),
    }
}

/// Opens (starts loading) or closes a room; a refusal goes to the log and
/// to the failed rooms (spec 6.2 Q3).
fn apply_room_order(
    args: &Args,
    order: ocw_server::rooms::RoomOrder,
    rooms: &mut Vec<Room>,
    loads: &mut Vec<RoomLoad>,
    failed: &mut Vec<RoomFailure>,
    net: Option<&mut NetServer>,
    follow: Option<&mut ocw_server::latest::LatestGrid>,
) {
    use ocw_server::rooms::{RoomOrder, check_id};
    match order {
        RoomOrder::Open(spec) => {
            // Asked for again: its last failure is forgotten.
            failed.retain(|(s, _)| s.id != spec.id);
            // A room that runs already stays as it is (only logged: it is
            // not a room that failed).
            if rooms.iter().any(|r| r.spec.id == spec.id)
                || loads.iter().any(|(s, _)| s.id == spec.id)
            {
                tracing::warn!(room = %spec.id, why = "it runs already", "room not opened");
                return;
            }
            // A room that is not valid (its route text, its event's rules,
            // its time of day) does not open (spec 6.2 *Rooms*).
            let (spec, invalid) = match spec.clone().checked() {
                Ok(s) => (s, None),
                Err(e) => (spec, Some(e)),
            };
            let refused = invalid.or_else(|| check_id(&spec.id).err()).or_else(|| {
                if rooms.len() + loads.len() >= args.max_rooms {
                    Some(format!(
                        "{} rooms run already (--max-rooms)",
                        args.max_rooms
                    ))
                } else {
                    None
                }
            });
            if let Some(why) = refused {
                room_failed(failed, spec, why);
                return;
            }
            let started = load_options(args).and_then(|opts| {
                let (tx, rx) = std::sync::mpsc::channel();
                // A room by its start place alone (spec 4.7.5 E6) rides
                // the server's own world there.
                let world = match (spec.world.as_str(), &args.world) {
                    ("", Some(own)) => own.clone(),
                    ("", None) => {
                        return Err(
                            "the room names only a start place and this server has no --world"
                                .to_string(),
                        );
                    }
                    (w, _) => w.to_owned(),
                };
                // One earth, rooms at different places (spec 4.7.5 *E4d –
                // built*): the room's own start in the earth spec.
                let world = match &spec.start {
                    Some(p) if ocw_server::latest::is_earth_spec(&world) => {
                        ocw_server::latest::earth_spec_at(&world, p.lat, p.lon)
                    }
                    _ => world,
                };
                // The followed grid's `latest` (spec 4.7.4 *The game
                // server follows the newest world version*): read again
                // now, the room opens on the newest good version and keeps
                // it.
                let (world, want) = match follow {
                    Some(f) if f.follows(&world) => {
                        let r = f.resolve(Some(&world), &opts.trust, opts.now_unix_s)?;
                        tracing::info!(room = %spec.id, version = %r.known.version, "the room opens on the newest world version");
                        (r.spec, Some(r.known))
                    }
                    _ => (world, None),
                };
                let route = spec.route.clone();
                let start_at = spec.start.clone();
                let route_text = spec.route_text.clone();
                let start = spec.start.as_ref().map(|s| s.place());
                let (neighbours, seed) = (!args.no_neighbours, args.seed);
                thread::Builder::new()
                    .name("ocw-room-load".into())
                    .spawn(move || {
                        let r = match &route_text {
                            // A route text made for this world (spec 6.2
                            // *Rooms*): refused when it names another.
                            Some(text) => ocw_server::worlds::load_course_text(
                                &world, text, &opts, neighbours, seed,
                            ),
                            // A free-ride room from its start place
                            // (spec 4.7.5 E2 part 2, W4).
                            None => ocw_server::worlds::load_course_from(
                                &world,
                                match route.as_deref() {
                                    Some(name) => ocw_server::worlds::CourseRoute::Package(name),
                                    None => ocw_server::worlds::CourseRoute::Free,
                                },
                                &opts,
                                neighbours,
                                seed,
                                !ocw_server::worlds::grid_full_load(),
                                start,
                            ),
                        };
                        // The version resolved, not one a moved `latest`
                        // named meanwhile.
                        let r = r.and_then(|(c, change, origin)| match &want {
                            Some(w) => ocw_server::latest::check_opened(change.grid.as_ref(), w)
                                .map(|()| (c, change, origin)),
                            None => Ok((c, change, origin)),
                        });
                        // A free ride from the room's start place: the
                        // road nearest it (spec 4.7.5 E6).
                        let r = r.and_then(|(c, change, origin)| match &start_at {
                            Some(at) if matches!(c, ocw_server::Course::FreeRide { .. }) => {
                                let p = origin.project(at.lat, at.lon);
                                Ok((
                                    ocw_server::worlds::with_start(c, (p[0], p[1]))?,
                                    change,
                                    origin,
                                ))
                            }
                            _ => Ok((c, change, origin)),
                        });
                        let _ = tx.send(r);
                    })
                    .map_err(|e| e.to_string())?;
                Ok(rx)
            });
            match started {
                Ok(rx) => {
                    tracing::info!(room = %spec.id, world = %spec.world, route = ?spec.route, "loading room");
                    loads.push((spec, rx));
                }
                Err(e) => room_failed(failed, spec, e),
            }
        }
        RoomOrder::Close { id, reason } => {
            failed.retain(|(s, _)| s.id != id);
            let before = rooms.len() + loads.len();
            rooms.retain(|r| r.spec.id != id);
            loads.retain(|(s, _)| s.id != id);
            if rooms.len() + loads.len() < before {
                tracing::info!(room = %id, %reason, "room closed");
                if let Some(n) = net {
                    n.close_room(&id, &reason);
                }
            }
        }
    }
}

/// The rooms whose world finished loading, each a session of its own with
/// the main room's settings, its own connection ids and voice room.
fn finish_room_loads(
    loads: &mut Vec<RoomLoad>,
    failed: &mut Vec<RoomFailure>,
    base: &ServerConfig,
    weather_provider: ocw_weather::real::Choice,
    opened: &mut u64,
) -> Vec<Room> {
    let mut done = Vec::new();
    let mut i = 0;
    while i < loads.len() {
        let result = match loads[i].1.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                i += 1;
                continue;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("the loading thread ended".into())
            }
        };
        let (spec, _) = loads.remove(i);
        match result {
            Ok((course, change, origin)) => {
                *opened += 1;
                let mut config = base.clone();
                config.voice = base
                    .voice
                    .as_ref()
                    .map(|v| ocw_server::rooms::voice_for(v, &spec.id));
                config.bots = spec.bots.unwrap_or(base.bots);
                config.geo_origin = Some(origin.origin());
                config.geo_projection = Some(origin);
                // An event in the real weather (spec 6.2 *Rooms*): the
                // place's, from the opening, and nobody changes it.
                if spec.event.as_ref().is_some_and(|e| e.real_weather()) {
                    config.real_weather = Some(base.real_weather.unwrap_or(weather_provider));
                    config.weather = None;
                    config.weather_access = ocw_server::ClockAccess::Nobody;
                }
                let mut server = GameServer::new(course, config);
                // The organiser, the scheduled event and the time of day.
                server.set_organiser(spec.organiser.clone());
                if let Some(ev) = &spec.event {
                    match ev.scheduled_in(&spec.id) {
                        Ok(s) => server.set_scheduled_event(Some(s)),
                        Err(e) => tracing::warn!(room = %spec.id, %e, "room event left out"),
                    }
                }
                if let Some(h) = spec.time_of_day
                    && let Err(e) = server.set_time_of_day(h)
                {
                    tracing::warn!(room = %spec.id, %e, "room time of day left out");
                }
                server.set_connection_base(ocw_server::rooms::connection_base(*opened));
                server.set_world_grid(change.grid.clone());
                // A room's own route text (an uploaded GPX, spec 6.2
                // *Rooms*): sent in every Welcome, never found by name.
                server.set_send_route_text(spec.route_text.is_some());
                server.set_weather_fetcher(Box::new(
                    ocw_server::realweather::http::HttpFetcher::default(),
                ));
                server.set_air_fetcher(ocw_server::live_air::http::default_fetcher());
                server.set_road_fetcher(ocw_server::live_road::http::default_fetcher());
                let mut join_world = JoinWorld::of(&change).starting_at(&server);
                join_world.route_from_server |= spec.route_text.is_some();
                // The room's place names its start (spec 4.7.5 E6).
                if let (Some(p), Some(name)) = (
                    join_world.place.as_mut(),
                    spec.start.as_ref().and_then(|s| s.name.clone()),
                ) {
                    p.name = Some(name);
                }
                done.push(Room {
                    world: join_world,
                    spec,
                    server,
                    took: Duration::ZERO,
                });
            }
            Err(e) => room_failed(failed, spec, format!("its world did not load: {e}")),
        }
    }
    done
}

/// Runs the server until `--seconds` pass or it is stopped (Ctrl-C, a
/// signal), with a hosted server's `extras` (none for the plain one).
pub fn run(args: &Args, extras: Extras) {
    let _diagnostics =
        ocw_diagnostics::arm(args.diagnostics.as_deref(), ocw_diagnostics::Role::Server);
    let Extras {
        auth,
        auth_required,
        credits,
        ownership,
        routes,
        mut observer,
        rooms: mut room_control,
        keep: _keep,
    } = extras;
    if auth_required && auth.is_none() {
        eprintln!("riders must sign in, but this server checks no sign-in");
        std::process::exit(2);
    }
    let args = args.clone();
    let mut route_sha256 = String::new();
    let mut geo_projection = None;
    // What the join link names (spec §6.2 *Join links*): the package and
    // the route.
    let mut link_world: (Option<String>, Option<String>) = (None, None);
    // What the join info names (--join-http, spec 11.5).
    let mut join_world = JoinWorld::default();
    let mut ridden = None;
    // A grid's `latest` (spec 4.7.4 *The game server follows the newest
    // world version*): the session and every room open on the newest
    // version whose root passes the signature check.
    let mut follow = args
        .world
        .as_deref()
        .and_then(ocw_server::latest::LatestGrid::of)
        .map(|f| f.with_state_dir(ocw_server::latest::LatestGrid::default_state_dir()));
    let course = match (&args.world, &args.route_file) {
        (Some(spec), _) => {
            let (spec, want) = match follow.as_mut() {
                Some(f) => {
                    let r = load_options(&args)
                        .and_then(|o| f.resolve(None, &o.trust, o.now_unix_s))
                        .unwrap_or_else(|e| {
                            eprintln!("{spec}: {e}");
                            std::process::exit(1);
                        });
                    tracing::info!(latest = %spec, version = %r.known.version, "following the newest world version: new rooms open on it");
                    (r.spec, Some(r.known))
                }
                None => (spec.clone(), None),
            };
            let (course, origin, change) = free_ride(&args, &spec);
            if let Some(w) = &want
                && let Err(e) = ocw_server::latest::check_opened(change.grid.as_ref(), w)
            {
                eprintln!("{spec}: {e}");
                std::process::exit(1);
            }
            geo_projection = Some(origin);
            ridden = Some(Ridden {
                change: change.clone(),
                origin,
            });
            join_world = JoinWorld::of(&change);
            join_world.note_newest(follow.as_ref());
            link_world = (
                Some(if change.package_id.starts_with("local/") {
                    change.package_id.clone()
                } else {
                    format!("{}@{}", change.package_id, change.version)
                }),
                (!change.route.is_empty()).then(|| link_route_name(&change.route)),
            );
            course
        }
        (None, Some(path)) => {
            let path = &route_file_path(path, ocw_worldstore::home::UserDirs::resolve().as_ref());
            let (route, sha) = load_route_file(path).unwrap_or_else(|e| {
                eprintln!("{}: {e}", path.display());
                std::process::exit(1);
            });
            tracing::info!(route = route.id(), sha256 = %sha, "route file");
            route_sha256 = sha;
            Course::Route(route)
        }
        (None, None) if args.test_route == "hills" => {
            link_world.1 = Some("hills".into());
            join_world.route = Some("hills".into());
            Course::Route(Route::test_hills())
        }
        (None, None) => {
            link_world.1 = Some("loop".into());
            join_world.route = Some("loop".into());
            Course::Route(Route::test_loop())
        }
    };
    match &course {
        Course::Route(route) => tracing::info!(
            route = route.name(),
            length_km = route.length() / 1000.0,
            bots = args.bots,
            "starting session"
        ),
        Course::FreeRide { net, .. } => tracing::info!(
            edges = net.graph().edges.len(),
            bots = args.bots,
            "starting free ride"
        ),
        Course::RouteRide { plan, .. } => tracing::info!(
            route = %plan.name,
            length_km = plan.length_m() / 1000.0,
            bots = args.bots,
            "starting route ride"
        ),
    }
    // Voice chat (spec §7): LiveKit from the options or the environment;
    // the API secret only from the environment (not visible in `ps`).
    // Without one, a server that others join starts the bundled voice
    // server (spec §7.1.1) before it opens its port, and with --upnp the
    // router's ports are opened (§7.1.7 Q4) – both on the hosting
    // services' own thread (`ocw_server::hosting`, shared with the app's
    // Host a ride).
    let (voice, services) = voice_setup(&args);
    let public_ip = services.as_ref().and_then(|s| s.status().public_ip);
    let base_config = ServerConfig {
        starts_when_seen: false,
        allow_dev_commands: args.dev_commands,
        photo_gap_s: Some(ocw_world::photo_share::GAP_S / args.photo_time_scale.max(1.0)),
        bots: args.bots,
        start_m: 0.0,
        max_riders: args.max_riders.map(|n| n as usize),
        allow_local_events: false,
        voice,
        clock_access: args.time_control,
        world_access: args.world_control,
        god_access: args.god_control,
        real_epoch_ms: None,
        allow_echo_bot: args.echo_bot,
        collisions: args.collisions == "on",
        chaotic_bots: args.chaotic_bots,
        bot_power: ocw_server::botpower::BotPower::new(
            args.bot_power.0,
            args.bot_power.1,
            args.bot_spread,
        ),
        damage: args.damage == "on",
        collision_access: args.collision_control,
        weather_access: args.weather_control,
        road_traffic: args.traffic,
        driver_manners: args.driver_manners,
        traffic_access: args.traffic_control,
        air_seed: None,
        weather: args
            .weather
            .as_deref()
            .filter(|w| *w != "real")
            .map(|w| ocw_weather::presets::preset(w).expect("checked by the parser")),
        weather_seed: None,
        geo_origin: geo_projection.map(|p: ocw_world::geo::Projection| p.origin()),
        geo_projection,
        // A route the host sent comes with its world switch (spec 2.7 Q2).
        sent_route: None,
        // A route file of the host's (spec 2.7 G1 (b)): sent as it is,
        // its off-road parts included.
        shared_route_text: args
            .route
            .as_deref()
            .and_then(ocw_server::shared_route_file_text),
        world_grid: None,
        real_weather: (args.weather.as_deref() == Some("real")).then_some(args.weather_provider),
        weather_physics: args.weather_physics == "on",
        auth,
        auth_required,
        hearts_credits: credits,
        ownership,
    };
    let mut server = GameServer::new(course, base_config.clone());
    if join_world.id.is_some() {
        join_world = join_world.starting_at(&server);
    }
    // A grid world: the version, root and blocks every Welcome names
    // (spec 4.7.4 S-3c).
    server.set_world_grid(ridden.as_ref().and_then(|r| r.change.grid.clone()));
    // Real weather (spec §14 Phase 9, S7): the server asks the providers,
    // never the clients.
    server.set_weather_fetcher(Box::new(
        ocw_server::realweather::http::HttpFetcher::default(),
    ));
    // Live aircraft (spec 14 Phase 18, 18E T10): fetched by the server
    // for its world while a rider wants them (adsb.lol; OCW_ADSB_LOL_KEY
    // for a key, OCW_LIVE_AIR_OFFLINE=1 for none).
    server.set_air_fetcher(ocw_server::live_air::http::default_fetcher());
    // Live road events (spec 14 Phase 18, 18E T13): the world's source
    // (Tenerife: the DGT's DATEX II feed) while a rider wants them;
    // OCW_LIVE_ROAD_OFFLINE=1 for none, OCW_LIVE_ROAD_FILE=FEED.xml for a
    // recorded feed.
    server.set_road_fetcher(ocw_server::live_road::http::default_fetcher());
    if args.echo_bot {
        tracing::info!("echo bots allowed: riders with the echo test on get one beside them");
    }
    let mut net = args
        .listen
        .map(|addr| listen(&args, addr, &link_world, public_ip));
    let stop = net.as_ref().map(NetServer::shutdown_on_signal);
    let join = start_join(&args, routes);
    if let Some(n) = &net {
        if let Some(board) = &join {
            board.set(&open_info(&args, n, &join_world, None, &server));
        }
        if let Some(o) = observer.as_mut() {
            o.page(&page_info(&args, n, &join_world));
        }
    }
    // When the WebTransport certificate was last checked for renewal.
    let mut cert_checked = Instant::now();
    // When the memory was last logged (spec 11.5 *Memory*).
    let mut memory_logged: Option<Instant> = None;
    let tick = Duration::from_secs_f64(SIM_DT);
    let mut next = Instant::now();
    // Time spent in the server tick (physics, bots, snapshot encoding) and
    // how late each tick starts against the fixed schedule.
    let mut stats = TickStats::default();
    let mut world_load: Option<WorldLoad> = None;
    // The rooms besides `main` (spec 6.2 *Rooms*): open, being loaded,
    // ordered (the options' at the start), and how many were opened
    // (their connection ids' ranges).
    let mut rooms: Vec<Room> = Vec::new();
    let mut room_loads: Vec<RoomLoad> = Vec::new();
    let mut room_failures: Vec<RoomFailure> = Vec::new();
    let mut room_orders: Vec<ocw_server::rooms::RoomOrder> = args
        .room
        .iter()
        .cloned()
        .map(ocw_server::rooms::RoomOrder::Open)
        .collect();
    let mut rooms_opened = 0u64;
    let mut join_rooms: Vec<ocw_server::net::JoinRoom> = Vec::new();
    let mut main_riders = 0;
    let mut last_traffic: Option<(u64, Instant)> = None;
    loop {
        let started = Instant::now();
        let late = if args.fast {
            Duration::ZERO
        } else {
            started.saturating_duration_since(next)
        };
        if let Some(net) = &mut net {
            net.pump(&mut RoomSet {
                main: &mut server,
                rooms: &mut rooms,
            });
        }
        let switched = pump_world_switch(
            &args,
            &mut server,
            net.as_mut(),
            &mut world_load,
            &mut ridden,
        );
        if let Some(change) = &switched {
            join_world = JoinWorld::of(change).starting_at(&server);
            join_world.note_newest(follow.as_ref());
        }
        let mut join_changed = switched.is_some();
        if let Some(n) = &mut net
            && cert_checked.elapsed() >= Duration::from_secs(60)
        {
            cert_checked = Instant::now();
            join_changed |= rotate_web_cert(&args, n);
        }
        if join_changed && let Some(n) = &net {
            if let Some(board) = &join {
                publish_join(&args, n, board, (&join_world, &server), &rooms, &join_rooms);
            }
            if let Some(o) = observer.as_mut() {
                o.page(&page_info(&args, n, &join_world));
            }
        }
        let recording = ocw_diagnostics::attached();
        let before_sim = recording.map(|_| started.elapsed());
        let mut parts = recording.map(|_| crate::TickTimes::default());
        let broadcast = server.tick_with_times(parts.as_mut());
        let main_sim = before_sim.map(|before| started.elapsed().saturating_sub(before));
        let directed = server.take_directed();
        if let Some(net) = &mut net {
            net.broadcast(&server, &broadcast);
            // A voice block's VoiceApart (spec §7.1.7 Q9): to one rider each.
            net.send_directed(directed, None);
        }
        // The further rooms (spec 6.2 *Rooms*): each its own session.
        for room in &mut rooms {
            let t = Instant::now();
            if let Some(req) = room.server.take_world_switch()
                && let Some(n) = net.as_mut()
            {
                n.send_to(
                    &[req.conn],
                    &ocw_server::result_message(false, "a ride's room keeps its world"),
                );
            }
            // Its scheduled event by the wall clock (spec 6.2 *Rooms*).
            room.server.poll_scheduled_event(ocw_server::unix_now_ms());
            let broadcast = room.server.tick();
            let directed = room.server.take_directed();
            if let Some(net) = &mut net {
                net.broadcast(&room.server, &broadcast);
                net.send_directed(directed, None);
            }
            room.took += t.elapsed();
        }
        let took = started.elapsed();
        stats.record(took, late, server.session().rider_count());
        if let Some(o) = observer.as_mut() {
            o.tick(&server, took, &join_world);
        }
        // The process's memory every 5 minutes (spec 11.5 *Memory*): an
        // out-of-memory kill leaves its curve in the log.
        if memory_logged.is_none_or(|t| t.elapsed() >= MEMORY_LOG_EVERY) {
            memory_logged = Some(Instant::now());
            if let Some((rss, peak)) = std::fs::read_to_string("/proc/self/status")
                .ok()
                .and_then(|s| rss_mb(&s))
            {
                tracing::info!(
                    rss_mb = rss,
                    peak_mb = peak,
                    riders = server.session().rider_count(),
                    "memory"
                );
            }
        }
        // Once a second: rooms loaded, opened and closed, the join info's
        // list of them.
        if server
            .session()
            .tick()
            .is_multiple_of(u64::from(SIM_TICK_HZ))
        {
            let statuses = room_statuses(&rooms, &room_loads, &room_failures);
            for room in &mut rooms {
                room.took = Duration::ZERO;
            }
            if let Some(o) = observer.as_mut() {
                o.rooms(&statuses);
            }
            if let Some(c) = room_control.as_mut() {
                room_orders.extend(c.poll(&statuses));
                // Planned and ended rides' notices for the join port
                // (spec 6.2 *Waiting for a ride's room*).
                if let (Some(notices), Some(board)) = (c.notices(), &join) {
                    board.set_notices(notices);
                }
            }
            for order in room_orders.drain(..) {
                apply_room_order(
                    &args,
                    order,
                    &mut rooms,
                    &mut room_loads,
                    &mut room_failures,
                    net.as_mut(),
                    follow.as_mut(),
                );
            }
            for room in finish_room_loads(
                &mut room_loads,
                &mut room_failures,
                &base_config,
                args.weather_provider,
                &mut rooms_opened,
            ) {
                tracing::info!(room = %room.spec.id, title = %room.spec.title, world = ?room.world.id, "room open");
                rooms.push(room);
            }
            // Each room's version and the newest known (the status page).
            for room in &mut rooms {
                room.world.note_newest(follow.as_ref());
            }
            join_world.note_newest(follow.as_ref());
            let listed = room_statuses(&rooms, &room_loads, &room_failures);
            if let (Some(board), Some(n)) = (&join, &net) {
                let list = join_rooms_of(&args, &listed);
                let riders = server.connections().count();
                if list != join_rooms || riders != main_riders {
                    join_rooms = list;
                    main_riders = riders;
                    publish_join(&args, n, board, (&join_world, &server), &rooms, &join_rooms);
                }
            }
        }
        let session = server.session();
        if session.tick().is_multiple_of(u64::from(SIM_TICK_HZ)) {
            for r in session.snapshot() {
                let track = session.track(r.id);
                let p = track.sample(r.state.distance).position;
                tracing::info!(
                    road = %track.name_at(r.state.distance),
                    x = format!("{:.0}", p[0]),
                    z = format!("{:.0}", p[2]),
                    t = format!("{:.0}s", session.time_s()),
                    rider = %r.id,
                    name = %r.name,
                    power_w = r.power_w.round(),
                    speed_kmh = format!("{:.1}", mps_to_kmh(r.state.speed)),
                    distance_km = format!("{:.3}", r.state.distance / 1000.0),
                );
            }
        }
        if let (Some(recording), Some(parts)) = (recording, parts) {
            // The server's existing tick stats stop after broadcast. Also
            // measure everything up to the sleep, including observer callbacks,
            // log writes and the once-a-second room housekeeping.
            let total = started.elapsed();
            recording.event(
                "tick",
                serde_json::json!({
                    "tick": server.session().tick(),
                    "work_us": took.as_micros(), "late_us": late.as_micros(),
                    "budget_us": tick.as_micros(), "fast": args.fast,
                    "before_sim_us": before_sim.unwrap_or_default().as_micros(),
                    "main_sim_us": main_sim.unwrap_or_default().as_micros(),
                    "feed_tiles_us": parts.feed_tiles.as_micros(),
                    "session_step_us": parts.session_step.as_micros(),
                    "total_us": total.as_micros(),
                    "rooms": 1 + rooms.len(),
                    "riders": server.session().rider_count()
                        + rooms.iter().map(|r| r.server.session().rider_count()).sum::<usize>(),
                }),
            );
            let generation = recording.generation();
            let first = last_traffic.is_none_or(|(g, _)| g != generation);
            if first {
                recording.event(
                    "simulation",
                    serde_json::json!({
                        "version": env!("CARGO_PKG_VERSION"), "commit": env!("OCW_COMMIT"),
                        "tick_hz": SIM_TICK_HZ, "fast": args.fast,
                    }),
                );
            }
            if first || last_traffic.is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(1)) {
                last_traffic = Some((generation, Instant::now()));
                if let Some(n) = &net {
                    let quic = n.counters(Transport::Quic);
                    let web = n.counters(Transport::WebTransport);
                    recording.event("network", serde_json::json!({
                        "traffic": n.traffic(), "web_peers": n.peers_on(Transport::WebTransport),
                        "messages_in": quic.messages_in + web.messages_in,
                        "connections": quic.connections + web.connections,
                        "silent": quic.silent + web.silent,
                    }));
                }
            }
        }
        if args.seconds > 0.0 && session.time_s() >= args.seconds {
            break;
        }
        if stop
            .as_ref()
            .is_some_and(|s| s.load(std::sync::atomic::Ordering::SeqCst))
        {
            tracing::info!("shutting down");
            break;
        }
        if !args.fast {
            next += tick;
            if let Some(wait) = next.checked_duration_since(Instant::now()) {
                thread::sleep(wait);
            }
        }
    }
    tracing::info!(
        ticks = stats.ticks(),
        mean_tick_us = format!("{:.1}", stats.mean_tick_us()),
        max_tick_us = format!("{:.1}", stats.max_tick_us()),
        budget_us = format!("{:.0}", SIM_DT * 1e6),
        over_budget = stats.over_budget(),
        late_ticks = stats.late_ticks(),
        max_late_ms = format!("{:.1}", stats.max_late_ms()),
        turns_refused = server.turns_refused().total(),
        "session finished"
    );
    let web = net
        .as_ref()
        .map(|n| n.counters(Transport::WebTransport))
        .unwrap_or_default();
    if net.as_ref().is_some_and(|n| n.web_addr().is_some()) {
        tracing::info!(
            sessions = web.connections,
            messages_in = web.messages_in,
            datagrams_in = web.datagrams_in,
            "WebTransport endpoint"
        );
    }
    if let Some(path) = &args.stats_file {
        // Before the shutdown: whoever is connected now stayed to the end.
        let session = server.session();
        let report = ServerReport {
            sim_time_s: session.time_s(),
            bots: args.bots,
            joined: server.joined().to_vec(),
            left: server.left().to_vec(),
            riders_at_end: session.rider_count(),
            route_id: if session.is_free_ride() {
                String::new()
            } else {
                session.route().id().to_owned()
            },
            route_sha256,
            web_sessions: web.connections,
            web_messages_in: web.messages_in,
            web_datagrams_in: web.datagrams_in,
            turns_refused: server.turns_refused().by_reason(),
            ..Default::default()
        }
        .with_timing(&stats, !args.fast);
        if let Err(e) = std::fs::write(path, report.to_json()) {
            eprintln!("{}: {e}", path.display());
        }
    }
    if let Some(o) = observer.as_mut() {
        o.finish();
    }
    if let Some(net) = net {
        net.shutdown();
    }
    // The voice server and the router's ports go with the game server.
    drop(services);
}

/// The voice of this server (spec §7, §7.1.1): an external LiveKit from
/// the options or the environment (the API secret only from the
/// environment, not visible in `ps`), else the bundled one started now for
/// a server that others join, else none – the log says why. With --upnp
/// the router's ports are opened too (§7.1.7 Q4). Both run on the hosting
/// services' thread (`ocw_server::hosting`), stopped when it is dropped.
fn voice_setup(
    args: &Args,
) -> (
    Option<ocw_server::voice::VoiceConfig>,
    Option<ocw_server::hosting::HostServices>,
) {
    use ocw_server::hosting::{HostServices, HostingOptions, VoicePlan};
    use ocw_server::voice::launcher::{self, LaunchOptions};
    let external = ocw_server::voice::VoiceConfig::from_parts(
        args.livekit_url.clone(),
        args.livekit_api_key.clone(),
        None,
        |k| std::env::var(k).ok(),
    )
    .unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let Some(listen) = args.listen else {
        if args.voice == "off" {
            tracing::info!("voice chat off (--voice off)");
            return (None, None);
        }
        if let Some(v) = &external {
            tracing::info!(url = %v.url, room = %v.session_room(), "voice chat on (external LiveKit)");
        } else {
            tracing::info!("voice chat off (no --listen: nobody to talk to)");
        }
        return (external, None);
    };
    let mut opts = HostingOptions {
        web_udp: args.webtransport.map(|a| a.port()),
        upnp: args.upnp.then(ocw_server::portmap::upnp::discover),
        ..HostingOptions::new(listen)
    };
    let mut voice = None;
    if args.voice == "off" {
        tracing::info!("voice chat off (--voice off)");
        opts.voice_off = "--voice off".into();
    } else if let Some(v) = external {
        tracing::info!(url = %v.url, room = %v.session_room(), "voice chat on (external LiveKit)");
        opts.voice_off = "an external LiveKit".into();
        voice = Some(v);
    } else {
        let exe = std::env::current_exe().ok();
        match launcher::find_binary(
            args.voice_server.as_deref(),
            exe.as_deref().and_then(std::path::Path::parent),
            std::env::var_os("PATH").as_deref(),
        ) {
            Ok(binary) => {
                opts.voice = Some(VoicePlan {
                    launch: LaunchOptions {
                        ports: args.voice_ports,
                        ..LaunchOptions::new(binary, launcher::default_state_dir())
                    },
                    public_host: args.voice_public_host.clone(),
                });
            }
            Err(e) => {
                tracing::warn!("voice chat off: {e}");
                opts.voice_off = e;
            }
        }
    }
    if opts.voice.is_none() && opts.upnp.is_none() {
        return (voice, None);
    }
    let services = HostServices::spawn(opts).unwrap_or_else(|e| {
        eprintln!("cannot start the hosting services: {e}");
        std::process::exit(1);
    });
    // The voice server before the port opens (the first riders get voice):
    // the router search, then at most the voice server's ready time.
    let within =
        ocw_server::portmap::SEARCH_TIMEOUT + launcher::READY_TIMEOUT + Duration::from_secs(5);
    if !services.wait_ready(within) {
        tracing::warn!(
            "the voice server and the router's ports are not ready yet; the game server starts anyway"
        );
    }
    let mut voice = voice.or_else(|| services.voice_config());
    if let (Some(url), Some(reach)) = (
        &args.voice_public_url,
        voice.as_mut().and_then(|v| v.reach.as_mut()),
    ) {
        tracing::info!(%url, "voice URL for riders from the internet");
        reach.public_url = Some(url.clone());
    }
    (voice, Some(services))
}

/// `--route-file PATH`: as given when it is there (or names a folder),
/// else a bare name in the OCW folder's `Routes/` (spec 3.2.4a) when it is
/// there.
pub fn route_file_path(
    path: &std::path::Path,
    dirs: Option<&ocw_worldstore::home::UserDirs>,
) -> std::path::PathBuf {
    let bare = path.components().count() == 1 && !path.is_absolute();
    if path.exists() || !bare {
        return path.to_path_buf();
    }
    match dirs.map(|d| d.routes.join(path)) {
        Some(p) if p.is_file() => p,
        _ => path.to_path_buf(),
    }
}

/// Loads an `ocw-route` file: the route and the SHA-256 of the file (so
/// clients can check they ride the same one).
fn load_route_file(path: &std::path::Path) -> Result<(Route, String), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    // The same hex SHA-256 as certificate fingerprints.
    let sha = ocw_server::net::tls::fingerprint(&bytes);
    let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    let file = ocw_world::RouteFile::parse(&text)?;
    let route = file.to_route().map_err(|e| e.to_string())?;
    Ok((route, sha))
}

/// Opens the QUIC endpoint and tells the user how to connect.
fn listen(
    args: &Args,
    addr: std::net::SocketAddr,
    (world, route): &(Option<String>, Option<String>),
    public_ip: Option<std::net::IpAddr>,
) -> NetServer {
    let identity = match &args.tls_dir {
        Some(dir) => ServerIdentity::load_or_create(dir),
        None => ServerIdentity::self_signed(),
    }
    .unwrap_or_else(|e| {
        eprintln!("TLS certificate: {e}");
        std::process::exit(1);
    });
    if args.no_gso {
        ocw_server::net::tls::set_segmentation_offload(false);
        tracing::info!("UDP segmentation offload off (--no-gso)");
    }
    if args.no_mtu_discovery {
        ocw_server::net::tls::set_mtu_discovery(false);
        tracing::info!("QUIC path MTU discovery off (--no-mtu-discovery): 1200-byte packets");
    }
    let mut net = NetServer::bind(addr, &identity).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    net.set_silence_timeout(silence_timeout(args.silence_timeout));
    match net.silence_timeout() {
        Some(t) => tracing::info!(
            seconds = t.as_secs_f64(),
            "silent riders: dropped after this long without a message"
        ),
        None => tracing::info!(
            "silent riders: kept as long as their connection lives (--silence-timeout 0)"
        ),
    }
    let local = net.local_addr();
    tracing::info!(addr = %local, cert_sha256 = net.fingerprint(), "listening (QUIC, UDP)");
    let host = if local.ip().is_unspecified() {
        "HOST".to_owned()
    } else if local.is_ipv6() {
        format!("[{}]", local.ip())
    } else {
        local.ip().to_string()
    };
    let port = if local.port() == DEFAULT_PORT {
        String::new()
    } else {
        format!(":{}", local.port())
    };
    // The join link first (spec §6.2 *Join links*): the kiosk reads both
    // once the "Clients connect with" lines are there.
    println!(
        "{}",
        ocw_server::net::join_lines(
            local,
            net.fingerprint(),
            world.as_deref(),
            route.as_deref(),
            public_ip
        )
    );
    println!(
        "Clients connect with:\n  ocw-desktop --server {host}{port} --server-cert {}",
        net.fingerprint()
    );
    if local.ip().is_loopback() || local.ip().is_unspecified() {
        println!("  (on this machine also: ocw-desktop --server 127.0.0.1{port} --insecure-dev)");
    }
    let mut net = net;
    if let Some(addr) = args.webtransport {
        let now = ocw_server::unix_now_ms() / 1000;
        let identity = match &args.tls_dir {
            Some(dir) => WebIdentity::load_or_create(dir, now).map(|(id, _)| id),
            None => WebIdentity::generate(now),
        }
        .unwrap_or_else(|e| {
            eprintln!("WebTransport certificate: {e}");
            std::process::exit(1);
        });
        let web = net
            .listen_webtransport(addr, identity, args.tls_dir.clone())
            .unwrap_or_else(|e| {
                eprintln!("{e}");
                std::process::exit(1);
            });
        announce_web(args, &net, web);
    }
    net
}

/// Logs and prints how browsers join (and writes --web-info-file).
fn announce_web(args: &Args, net: &NetServer, addr: std::net::SocketAddr) {
    use ocw_server::net::webtransport;
    let hash = net.web_cert_hash().unwrap_or_default();
    let hashes = net.web_cert_hashes();
    let not_after = net.web_cert_not_after().unwrap_or_default();
    let url = webtransport::url_for(addr);
    tracing::info!(addr = %addr, cert_hash = %hash, not_after_unix_s = not_after, "listening (WebTransport, UDP)");
    println!(
        "Browsers join with the page options:
  ?{}
  (the certificate is valid until {} UTC; it is renewed two days before, then the page needs the new cert-hash)",
        webtransport::page_query(&url, &hash),
        utc(not_after)
    );
    if let Some(path) = &args.web_info_file {
        let mut info = serde_json::json!({
            "url": url,
            "port": addr.port(),
            "cert_hash": hash,
            "cert_hashes": hashes,
            "not_after_unix_s": not_after,
            "query": webtransport::page_query(&url, &hash),
        });
        // Behind a hosting's address translation (spec 11.5) the
        // bound address is an inner one: pages from the internet use the
        // public host.
        if let Some(public) = public_web_url(args.voice_public_host.as_deref(), addr.port()) {
            info["public_query"] = webtransport::page_query(&public, &hash).into();
            info["public_url"] = public.into();
        }
        if let Err(e) = std::fs::write(
            path,
            format!(
                "{info:#}
"
            ),
        ) {
            eprintln!("{}: {e}", path.display());
        }
    }
}

/// The WebTransport URL riders from the internet use: `https://HOST:PORT`
/// with the public host (`--voice-public-host`), when one is given.
fn public_web_url(public_host: Option<&str>, port: u16) -> Option<String> {
    let host = public_host.filter(|h| !h.is_empty())?;
    Some(format!(
        "https://{}:{port}",
        ocw_server::voice::url_host(host)
    ))
}

/// Renews the WebTransport certificate when it nears its end (and
/// announces the next one a day before). Returns whether the hashes
/// changed.
fn rotate_web_cert(args: &Args, net: &mut NetServer) -> bool {
    use ocw_server::net::WebCertChange;
    let now = ocw_server::unix_now_ms() / 1000;
    match net.rotate_web_cert(now) {
        Ok(Some(change)) => {
            match &change {
                WebCertChange::Announced { next } => tracing::info!(
                    next_cert_hash = %next,
                    "next WebTransport certificate announced (join info: both hashes)"
                ),
                WebCertChange::Renewed { hash } => tracing::warn!(
                    cert_hash = %hash,
                    "WebTransport certificate renewed: pages need the new cert-hash"
                ),
            }
            if let Some(addr) = net.web_addr() {
                announce_web(args, net, addr);
            }
            true
        }
        Ok(None) => false,
        Err(e) => {
            tracing::error!(%e, "WebTransport certificate renewal failed");
            false
        }
    }
}

/// The world the join info names (spec 11.5 *Join info*).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JoinWorld {
    /// The package's manifest id (none: a test route or route file).
    pub id: Option<String>,
    /// The region's name for people.
    pub name: Option<String>,
    pub version: Option<u64>,
    /// The package file's SHA-256 (hex).
    pub sha256: Option<String>,
    pub route: Option<String>,
    /// A grid world's version (spec 4.7.4 S-3c).
    pub grid_version: Option<String>,
    /// The newest version of the grid this world's `latest` names that
    /// the server knows (spec 4.7.4 *The game server follows the newest
    /// world version*): set only for a world opened on the followed
    /// `latest`; the same as `grid_version` while nothing newer is known.
    /// For the status page, never in the join info.
    pub newest_grid_version: Option<String>,
    /// Where its riders start (metres x, z; the join info's
    /// `world_start`, spec 4.7.4 *The browser's lean grid ride*).
    pub start: Option<[i64; 2]>,
    /// The route is the server's own (a room's route text or a library
    /// route's edge list): clients take it from the Welcome, `route` is
    /// only its name (the join info's `route_from_server`).
    pub route_from_server: bool,
    /// Where its riders start as a place (the join info's `start`, spec
    /// 4.7.5 E6): on the globe, named by the room's place or the start
    /// road.
    pub place: Option<ocw_server::net::JoinStart>,
    /// The earth version it rides and its root file's SHA-256 (hex; spec
    /// 4.7.5 *E4d – built*): the pin the join info names as
    /// `earth_version` and `earth_root_sha256`. None: not the earth root.
    pub earth: Option<(String, String)>,
}

impl JoinWorld {
    pub fn of(change: &ocw_protocol::v1::WorldChange) -> Self {
        Self {
            id: Some(change.package_id.clone()),
            name: (!change.name.is_empty()).then(|| change.name.clone()),
            version: (change.version > 0).then_some(change.version),
            sha256: (!change.content_sha256.is_empty()).then(|| {
                change
                    .content_sha256
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect()
            }),
            route: (!change.route.is_empty()).then(|| change.route.clone()),
            grid_version: change.grid.as_ref().map(|g| g.version.clone()),
            newest_grid_version: None,
            start: None,
            route_from_server: change.route_edges.is_some(),
            place: None,
            earth: change.grid.as_ref().filter(|g| g.earth).map(|g| {
                (
                    g.version.clone(),
                    g.root_sha256.iter().map(|b| format!("{b:02x}")).collect(),
                )
            }),
        }
    }

    /// A newer version of its grid than the one it rides, when the
    /// server knows one (spec 4.7.4 *The game server follows the newest
    /// world version*: the status page's "newer version known").
    pub fn newer_grid_version(&self) -> Option<&str> {
        let newest = self.newest_grid_version.as_deref()?;
        (Some(newest) != self.grid_version.as_deref()).then_some(newest)
    }

    /// Notes the newest version `follow` knows when this world rides a
    /// version it opened (none else).
    pub fn note_newest(&mut self, follow: Option<&ocw_server::latest::LatestGrid>) {
        self.newest_grid_version = follow.and_then(|f| {
            let opened = f.opened(self.grid_version.as_deref()?, self.sha256.as_deref()?);
            opened.then(|| f.newest().map(|n| n.version.clone()))?
        });
    }

    /// The same with the start place of `server`'s session.
    pub fn starting_at(mut self, server: &GameServer) -> Self {
        self.start = server
            .session()
            .start_place()
            .map(|p| [p[0].round() as i64, p[1].round() as i64]);
        self.place = start_place_of(server);
        self
    }
}

/// Where `server`'s riders start, as a place on the globe (spec 4.7.5
/// E6): its start point unprojected, named by the road there.
pub fn start_place_of(server: &GameServer) -> Option<ocw_server::net::JoinStart> {
    let p = server.session().start_place()?;
    let (lat, lon) = server.geo_projection()?.unproject(p);
    let name = server.session().network().and_then(|net| {
        let (edge, _, _, _) = net.nearest_within([p[0], p[1]], 50.0)?;
        net.edge(edge).name.clone()
    });
    Some(ocw_server::net::JoinStart::new(lat, lon, name))
}

/// Starts --join-http (spec 11.5 *Join info*), with a hosted server's
/// more answers (`routes`).
fn start_join(
    args: &Args,
    routes: Option<std::sync::Arc<dyn ocw_server::net::join_http::ExtraRoutes>>,
) -> Option<ocw_server::net::JoinBoard> {
    let addr = args.join_http?;
    let upstream = match args.join_upstream.as_deref() {
        Some("none") => None,
        Some(a) => Some(a.parse().unwrap_or_else(|e| {
            eprintln!("--join-upstream {a}: {e}");
            std::process::exit(2);
        })),
        None => Some(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            args.voice_ports.signal,
        ))),
    };
    let board = ocw_server::net::JoinBoard::default();
    match ocw_server::net::JoinFront::spawn_with(addr, upstream, board.clone(), routes) {
        Ok(front) => {
            tracing::info!(addr = %front.local_addr(), upstream = ?upstream, path = ocw_server::net::join_http::PATH, "join info for pages (HTTP)");
            Some(board)
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}

/// What a page about this server names now: the desktop join link with
/// the public host, and the world.
fn page_info(args: &Args, net: &NetServer, world: &JoinWorld) -> Page {
    let local = net.local_addr();
    let link_world = world.id.as_ref().map(|id| match world.version {
        Some(v) if !id.starts_with("local/") => format!("{id}@{v}"),
        _ => id.clone(),
    });
    let desktop_link = match args.voice_public_host.as_deref().filter(|h| !h.is_empty()) {
        Some(host) => {
            let mut l = ocw_protocol::join::JoinLink::new(host.to_owned(), local.port());
            l.cert = Some(net.fingerprint().to_string());
            l.world = link_world;
            l.route = world.route.clone();
            l.route_from_server = world.route_from_server && world.route.is_some();
            l.to_link()
        }
        None => ocw_server::net::join_links(
            local,
            net.fingerprint(),
            link_world.as_deref(),
            world.route.as_deref(),
        )
        .into_iter()
        .next()
        .unwrap_or_default(),
    };
    Page {
        desktop_link,
        world: world.clone(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        commit: env!("OCW_COMMIT").to_owned(),
        build: resolve_build_info(
            args.build_info.as_deref(),
            std::env::var("OCW_BUILD_INFO").ok().as_deref(),
        ),
    }
}

/// `--earth-root-url`: an https URL (http only for localhost tests) of an
/// earth folder's `root.json`.
fn parse_earth_root_url(s: &str) -> Result<String, String> {
    let u = parse_manifest_url(s)?;
    if u.ends_with("/root.json") {
        Ok(u)
    } else {
        Err("expected the URL of an earth folder's root.json".into())
    }
}

/// `--world-manifest-url` must be an https URL (http only for localhost
/// tests) without spaces.
fn parse_manifest_url(s: &str) -> Result<String, String> {
    let local = ["http://localhost", "http://127.0.0.1", "http://[::1]"]
        .iter()
        .any(|p| s.strip_prefix(p).is_some_and(|r| r.starts_with([':', '/'])));
    let ok = (s.starts_with("https://") || local)
        && !s.contains(|c: char| c.is_whitespace() || c == '"' || c.is_control());
    if ok {
        Ok(s.to_owned())
    } else {
        Err("expected an https:// URL without spaces".into())
    }
}

/// The manifest URL of `world` from the `--world-manifest-url` template:
/// `<id>` and `<version>` replaced; a template without them names one
/// world and is given for the main room only (`in_room` false). None
/// without a template, for a world without id (a test route) or, when
/// the template needs a version, without one.
///
/// A grid world (spec 4.7.4 *The game server follows the newest world
/// version*): `<grid-version>` is replaced by its version, and a template
/// naming a grid version's root (`…/grid/<v>/root.json`) names the root of
/// the world's own version instead – both for every room, so each room's
/// join info names the version that room rides.
fn manifest_url(template: Option<&str>, world: &JoinWorld, in_room: bool) -> Option<String> {
    let t = template?;
    // The earth root is named by `earth_root` (spec 4.7.5 *E4d – built*).
    if world.earth.is_some() {
        return None;
    }
    if t.contains("<grid-version>") {
        return Some(t.replace("<grid-version>", world.grid_version.as_deref()?));
    }
    if let Some(v) = world.grid_version.as_deref()
        && let Some(dir) = t.strip_suffix("/root.json")
        && let Some((grid, _)) = dir.rsplit_once('/')
        && grid.ends_with("/grid")
    {
        return Some(format!("{grid}/{v}/root.json"));
    }
    let id = world.id.as_deref()?;
    if !t.contains("<id>") && !t.contains("<version>") {
        return (!in_room).then(|| t.to_owned());
    }
    let mut u = t.replace("<id>", id);
    if u.contains("<version>") {
        u = u.replace("<version>", &world.version?.to_string());
    }
    Some(u)
}

/// A room's join info with what its riders make of it now: how many they
/// are, whether it is full, whether they may start at a place of their own.
fn open_info(
    args: &Args,
    net: &NetServer,
    world: &JoinWorld,
    room: Option<&str>,
    server: &GameServer,
) -> ocw_server::net::JoinInfo {
    let mut info = join_info(args, net, world, room);
    info.riders = server.connections().count();
    info.full = is_full(args, info.riders);
    info.any_start = server.starts_at_place();
    info
}

/// Whether a room with `riders` takes no more (`--max-riders`).
fn is_full(args: &Args, riders: usize) -> bool {
    args.max_riders.is_some_and(|max| riders >= max as usize)
}

/// Publishes the join info of `main` (its world and server) with the list
/// of the rooms, and that of every open room.
fn publish_join(
    args: &Args,
    net: &NetServer,
    board: &ocw_server::net::JoinBoard,
    (world, server): (&JoinWorld, &GameServer),
    rooms: &[Room],
    list: &[ocw_server::net::JoinRoom],
) {
    let mut main = open_info(args, net, world, None, server);
    main.rooms = list.to_vec();
    board.set(&main);
    board.set_rooms(
        &rooms
            .iter()
            .map(|r| open_info(args, net, &r.world, Some(&r.spec.id), &r.server))
            .collect::<Vec<_>>(),
    );
}

/// The join info of this server now: the public WebTransport URL, the
/// hashes, the voice URL, the world.
fn join_info(
    args: &Args,
    net: &NetServer,
    world: &JoinWorld,
    room: Option<&str>,
) -> ocw_server::net::JoinInfo {
    use ocw_server::net::webtransport;
    let addr = net.web_addr().unwrap_or_else(|| net.local_addr());
    ocw_server::net::JoinInfo {
        webtransport: public_web_url(args.voice_public_host.as_deref(), addr.port())
            .unwrap_or_else(|| webtransport::url_for(addr)),
        cert_hashes: net.web_cert_hashes(),
        not_after_unix_s: net.web_cert_not_after().unwrap_or_default(),
        voice: args.voice_public_url.clone(),
        world: world.id.clone(),
        world_version: world.version,
        world_sha256: world.sha256.clone(),
        // An earth version is named as such (spec 4.7.5 *E4d – built*),
        // never as a grid version: an app up to 0.2.14 would look for it
        // under `worlds/grid/` (it is refused in the Hello instead).
        world_grid_version: world.grid_version.clone().filter(|_| world.earth.is_none()),
        earth_version: world.earth.as_ref().map(|e| e.0.clone()),
        earth_root_sha256: world.earth.as_ref().map(|e| e.1.clone()),
        earth_root: args
            .earth_root_url
            .clone()
            .filter(|_| world.earth.is_some()),
        world_manifest: manifest_url(args.world_manifest_url.as_deref(), world, room.is_some()),
        world_start: world.start,
        start: world.place.clone(),
        route: world.route.clone(),
        route_from_server: world.route_from_server && world.route.is_some(),
        query: String::new(),
        join: public_join_link(
            args.voice_public_host.as_deref(),
            net.local_addr().port(),
            net.fingerprint(),
            world,
            room,
        ),
        room: room.map(str::to_owned),
        ..Default::default()
    }
    .with_query()
}

/// The desktop's QUIC join link for riders from the internet (the join
/// info's `join`, spec 11.5): the public host, the QUIC port and
/// fingerprint, the world as `ID@VERSION` (a local package by its id) and
/// the route. None without a public host.
fn public_join_link(
    public_host: Option<&str>,
    port: u16,
    fingerprint: &str,
    world: &JoinWorld,
    room: Option<&str>,
) -> Option<String> {
    let host = public_host.filter(|h| !h.is_empty())?;
    let mut link = ocw_protocol::join::JoinLink::new(host, port);
    link.cert = Some(fingerprint.to_owned());
    link.world = world.id.as_ref().map(|id| match world.version {
        Some(v) if !id.starts_with("local/") => format!("{id}@{v}"),
        _ => id.clone(),
    });
    link.route = world.route.clone();
    link.route_from_server = world.route_from_server && world.route.is_some();
    link.room = room.map(str::to_owned);
    Some(link.to_link())
}

/// A Unix time as `YYYY-MM-DD HH:MM` (UTC).
fn utc(unix_s: i64) -> String {
    let days = unix_s.div_euclid(86_400);
    let secs = unix_s.rem_euclid(86_400);
    // Civil date from days since 1970 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        secs / 3600,
        secs % 3600 / 60
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn build_info_option_wins_over_the_environment() {
        use super::{Args, Page, resolve_build_info};
        use clap::Parser;
        assert_eq!(resolve_build_info(Some("a"), Some("b")), "a");
        assert_eq!(resolve_build_info(None, Some(" b ")), "b");
        assert_eq!(resolve_build_info(Some(" "), Some("b")), "b");
        assert_eq!(resolve_build_info(None, None), "");
        let a = Args::try_parse_from(["ocw-server", "--build-info", "bundle-7"]).unwrap();
        assert_eq!(a.build_info.as_deref(), Some("bundle-7"));
        assert!(
            Args::try_parse_from(["ocw-server"])
                .unwrap()
                .build_info
                .is_none()
        );
        // The commit comes from the same build source as the apps.
        let c = env!("OCW_COMMIT");
        assert!(
            c.is_empty() || c.chars().next().unwrap().is_ascii_alphanumeric(),
            "{c}"
        );
        assert_eq!(Page::default().commit, "");
    }

    /// The server finds the rider's routes in the same OCW folder as the
    /// game and OCW Studio (spec 3.2.4a): one resolver.
    #[test]
    fn route_files_come_from_the_ocw_folder() {
        use ocw_worldstore::home::{Source, UserDirs};
        let t = std::env::temp_dir().join(format!("ocw-server-home-{}", std::process::id()));
        let dirs = UserDirs::at(&t.join("OCW"), Source::Env);
        std::fs::create_dir_all(&dirs.routes).unwrap();
        std::fs::write(dirs.routes.join("ada-loop.ocwroute"), "x").unwrap();
        let p = super::route_file_path(std::path::Path::new("ada-loop.ocwroute"), Some(&dirs));
        assert_eq!(p, dirs.routes.join("ada-loop.ocwroute"));
        // Not there: as given (the error names it); a path: as given.
        let p = super::route_file_path(std::path::Path::new("none.ocwroute"), Some(&dirs));
        assert_eq!(p, std::path::PathBuf::from("none.ocwroute"));
        let p = super::route_file_path(std::path::Path::new("sub/ada-loop.ocwroute"), Some(&dirs));
        assert_eq!(p, std::path::PathBuf::from("sub/ada-loop.ocwroute"));
        // The same resolver as the game's and Studio's.
        assert_eq!(
            UserDirs::resolve().map(|d| d.routes),
            ocw_worldstore::home::UserDirs::resolve_with(
                &ocw_worldstore::home::System::current(),
                &|k| std::env::var_os(k)
            )
            .map(|d| d.routes)
        );
        let _ = std::fs::remove_dir_all(&t);
    }

    use super::*;
    use clap::Parser;

    /// UPnP is off for the headless server unless asked (spec §7.1.7 Q4),
    /// and needs --listen (nothing to open otherwise).
    #[test]
    fn upnp_is_off_by_default_for_the_headless_server() {
        let a = Args::try_parse_from(["ocw-server", "--listen"]).unwrap();
        assert!(!a.upnp);
        let a = Args::try_parse_from(["ocw-server", "--listen", "--upnp"]).unwrap();
        assert!(a.upnp);
        assert!(Args::try_parse_from(["ocw-server", "--upnp"]).is_err());
    }

    /// The memory log line's numbers come from /proc/self/status.
    #[test]
    fn memory_is_read_from_the_process_status() {
        let status = "Name:\tocw-server\nVmHWM:\t  532240 kB\nVmRSS:\t  205464 kB\nThreads:\t4\n";
        assert_eq!(rss_mb(status), Some((200, 519)));
        assert_eq!(rss_mb("Name:\tocw-server\n"), None);
    }

    /// The public WebTransport URL of web-info.json (spec 11.5): the
    /// public host with the bound port, IPv6 in brackets.
    #[test]
    fn public_web_url_names_the_public_host() {
        assert_eq!(
            public_web_url(Some("203.0.113.7"), 47801).as_deref(),
            Some("https://203.0.113.7:47801")
        );
        assert_eq!(
            public_web_url(Some("2001:db8::7"), 47801).as_deref(),
            Some("https://[2001:db8::7]:47801")
        );
        assert_eq!(public_web_url(Some(""), 47801), None);
        assert_eq!(public_web_url(None, 47801), None);
    }

    /// The join info's QUIC link (spec 11.5): public host, fingerprint,
    /// world with its version; none without a public host.
    #[test]
    fn public_join_link_names_host_fingerprint_and_world() {
        let fp = "ab".repeat(32);
        let w = JoinWorld {
            id: Some("liechtenstein".into()),
            version: Some(10),
            ..JoinWorld::default()
        };
        assert_eq!(
            public_join_link(Some("203.0.113.7"), 47800, &fp, &w, None),
            Some(format!(
                "ocw://203.0.113.7?cert={fp}&world=liechtenstein@10"
            ))
        );
        let hills = JoinWorld {
            route: Some("hills".into()),
            ..JoinWorld::default()
        };
        assert_eq!(
            public_join_link(Some("203.0.113.7"), 47900, &fp, &hills, None),
            Some(format!("ocw://203.0.113.7:47900?cert={fp}&route=hills"))
        );
        assert_eq!(public_join_link(None, 47800, &fp, &w, None), None);
        assert_eq!(public_join_link(Some(""), 47800, &fp, &w, None), None);
    }

    /// `--world-manifest-url`: placeholders per world, room entries, no
    /// field without a version, refused values.
    #[test]
    fn world_manifest_url_is_filled_per_world() {
        let t = Some("https://files.example.org/ride/worlds/<id>/<version>/manifest.json");
        let tenerife = JoinWorld {
            id: Some("europe/spain/tenerife".into()),
            version: Some(18),
            ..JoinWorld::default()
        };
        assert_eq!(
            manifest_url(t, &tenerife, false).as_deref(),
            Some("https://files.example.org/ride/worlds/europe/spain/tenerife/18/manifest.json")
        );
        assert_eq!(
            manifest_url(t, &tenerife, true),
            manifest_url(t, &tenerife, false)
        );
        assert_eq!(manifest_url(None, &tenerife, false), None);
        assert_eq!(manifest_url(t, &JoinWorld::default(), false), None);
        let unversioned = JoinWorld {
            version: None,
            ..tenerife.clone()
        };
        assert_eq!(manifest_url(t, &unversioned, false), None);
        let fixed = Some("https://files.example.org/m.json");
        assert_eq!(manifest_url(fixed, &tenerife, false).as_deref(), fixed);
        assert_eq!(manifest_url(fixed, &tenerife, true), None);
        // A grid world (spec 4.7.4 *The game server follows the newest
        // world version*): its own version's root, in every room.
        let grid = JoinWorld {
            id: Some("grid/32n/blackforest-north".into()),
            grid_version: Some("bf-2".into()),
            ..JoinWorld::default()
        };
        let root = "https://files.example.org/worlds/grid/bf-2/root.json";
        for t in [
            "https://files.example.org/worlds/grid/<grid-version>/root.json",
            "https://files.example.org/worlds/grid/bf-1/root.json",
            "https://files.example.org/worlds/grid/latest/root.json",
        ] {
            for in_room in [false, true] {
                assert_eq!(
                    manifest_url(Some(t), &grid, in_room).as_deref(),
                    Some(root),
                    "{t}"
                );
            }
        }
        let placeholder = Some("https://files.example.org/worlds/grid/<grid-version>/root.json");
        assert_eq!(manifest_url(placeholder, &tenerife, false), None);
        let a = Args::try_parse_from([
            "ocw-server",
            "--world-manifest-url",
            "https://x.example/m.json",
        ])
        .unwrap();
        assert_eq!(
            a.world_manifest_url.as_deref(),
            Some("https://x.example/m.json")
        );
        assert!(Args::try_parse_from(["ocw-server", "--world-manifest-url", "ftp://x"]).is_err());
        // http only on this computer (a local test site).
        for local in [
            "http://127.0.0.1:8080/w/m.json",
            "http://localhost/w/m.json",
        ] {
            assert!(parse_manifest_url(local).is_ok(), "{local}");
        }
        for bad in [
            "http://127.0.0.1.example.org/m.json",
            "http://files.example.org/m.json",
        ] {
            assert!(parse_manifest_url(bad).is_err(), "{bad}");
        }
        assert!(
            Args::try_parse_from(["ocw-server"])
                .unwrap()
                .world_manifest_url
                .is_none()
        );
    }

    /// --silence-timeout (spec 6.2 *Silent riders*): 30 s by default (the
    /// QUIC idle timeout), fractions allowed, 0 turns the rule off.
    #[test]
    fn the_silence_timeout_defaults_to_the_idle_timeout_and_0_is_off() {
        let secs = |extra: &[&str]| {
            let mut a = vec!["ocw-server", "--listen"];
            a.extend_from_slice(extra);
            Args::try_parse_from(a).map(|a| silence_timeout(a.silence_timeout))
        };
        assert_eq!(
            secs(&[]).unwrap(),
            Some(ocw_server::net::SILENCE_TIMEOUT),
            "the default"
        );
        assert_eq!(
            secs(&["--silence-timeout", "12.5"]).unwrap(),
            Some(Duration::from_millis(12_500))
        );
        assert_eq!(secs(&["--silence-timeout", "0"]).unwrap(), None);
        for bad in ["-1", "soon", "NaN", "inf"] {
            assert!(secs(&["--silence-timeout", bad]).is_err(), "{bad}");
        }
    }

    /// --join-http (spec 11.5 *Join info*) needs WebTransport; its
    /// upstream is an address or `none`.
    #[test]
    fn join_http_needs_webtransport() {
        let a = Args::try_parse_from([
            "ocw-server",
            "--listen",
            "--webtransport",
            "--join-http",
            "0.0.0.0:8080",
        ])
        .unwrap();
        assert_eq!(a.join_http, Some("0.0.0.0:8080".parse().unwrap()));
        assert!(a.join_upstream.is_none());
        assert!(
            Args::try_parse_from(["ocw-server", "--listen", "--join-http", "0.0.0.0:8080"])
                .is_err()
        );
        assert!(Args::try_parse_from(["ocw-server", "--join-upstream", "none"]).is_err());
    }

    /// --no-gso (spec 11.5) only beside --listen.
    #[test]
    fn no_gso_needs_listen() {
        assert!(
            Args::try_parse_from(["ocw-server", "--listen", "--no-gso"])
                .unwrap()
                .no_gso
        );
        assert!(
            !Args::try_parse_from(["ocw-server", "--listen"])
                .unwrap()
                .no_gso
        );
        assert!(Args::try_parse_from(["ocw-server", "--no-gso"]).is_err());
        assert!(
            Args::try_parse_from(["ocw-server", "--listen", "--no-mtu-discovery"])
                .unwrap()
                .no_mtu_discovery
        );
        assert!(Args::try_parse_from(["ocw-server", "--no-mtu-discovery"]).is_err());
    }

    /// --voice-public-url (spec 11.5): a ws:// or wss:// URL with a host,
    /// only beside --listen; a trailing slash is dropped.
    #[test]
    fn voice_public_url_is_a_websocket_url() {
        let a = Args::try_parse_from([
            "ocw-server",
            "--listen",
            "--voice-public-url",
            "wss://ride.example.org/",
        ])
        .unwrap();
        assert_eq!(
            a.voice_public_url.as_deref(),
            Some("wss://ride.example.org")
        );
        assert_eq!(
            parse_voice_url("ws://203.0.113.7:7880").as_deref(),
            Ok("ws://203.0.113.7:7880")
        );
        for bad in [
            "https://ride.example.org",
            "wss://",
            "wss:///x",
            "ride.example.org",
        ] {
            assert!(parse_voice_url(bad).is_err(), "{bad}");
        }
        assert!(
            Args::try_parse_from(["ocw-server", "--voice-public-url", "wss://x.example"]).is_err()
        );
    }

    /// Spec 6.2 Q3 (c): every reason a room does not open makes it
    /// `failed` with that reason in the status; it is never in the riders'
    /// join info; asking for it again (or closing it) clears the failure.
    #[test]
    fn rooms_that_do_not_open_are_failed_with_their_reason() {
        use ocw_server::rooms::{RoomOrder, RoomSpec, RoomState};
        let args = Args::try_parse_from(["ocw-server", "--max-rooms", "1"]).unwrap();
        let room = |v: serde_json::Value| -> RoomSpec { serde_json::from_value(v).unwrap() };
        let (mut rooms, mut loads, mut failed) = (Vec::new(), Vec::new(), Vec::new());
        let open = |spec: RoomSpec,
                    rooms: &mut Vec<Room>,
                    loads: &mut Vec<RoomLoad>,
                    failed: &mut Vec<RoomFailure>| {
            apply_room_order(
                &args,
                RoomOrder::Open(spec),
                rooms,
                loads,
                failed,
                None,
                None,
            );
        };
        let error = |failed: &[RoomFailure], id: &str| {
            let st = room_statuses(&[], &[], failed);
            let s = st.iter().find(|s| s.spec.id == id).expect("listed");
            assert_eq!(s.state, RoomState::Failed);
            assert_eq!(s.state.word(), "failed");
            s.error.clone().expect("a reason")
        };
        // Not valid: a route and a route text both.
        open(
            room(
                serde_json::json!({"id": "both", "world": "testland", "route": "Test Loop",
                "route_text": "ocw-graph-route 1\npackage Testland 00000000000000ab\n"}),
            ),
            &mut rooms,
            &mut loads,
            &mut failed,
        );
        assert!(error(&failed, "both").contains("route"), "{failed:?}");
        // Not valid: the event's rules (a pen over 15 minutes).
        open(
            room(
                serde_json::json!({"id": "long-pen", "world": "testland", "route": "Test Loop",
                "event": {"kind": "race", "start_unix_s": 1_800_000_600_i64, "pen_s": 1200}}),
            ),
            &mut rooms,
            &mut loads,
            &mut failed,
        );
        assert!(error(&failed, "long-pen").contains("pen_s"), "{failed:?}");
        // A room id that may not be.
        open(
            room(serde_json::json!({"id": "main", "world": "testland"})),
            &mut rooms,
            &mut loads,
            &mut failed,
        );
        assert!(!error(&failed, "main").is_empty());
        // A room by its start place alone (spec 4.7.5 E6) on a server
        // without a world of its own.
        open(
            room(serde_json::json!({"id": "vaduz-morning",
                "start": {"lat": 47.141, "lon": 9.521, "name": "Vaduz"}})),
            &mut rooms,
            &mut loads,
            &mut failed,
        );
        assert!(
            error(&failed, "vaduz-morning").contains("no --world"),
            "{failed:?}"
        );
        // --max-rooms: one loads already.
        let (tx, rx) = std::sync::mpsc::channel();
        loads.push((
            room(serde_json::json!({"id": "first", "world": "testland"})),
            rx,
        ));
        open(
            room(serde_json::json!({"id": "second", "world": "testland"})),
            &mut rooms,
            &mut loads,
            &mut failed,
        );
        assert!(
            error(&failed, "second").contains("--max-rooms"),
            "{failed:?}"
        );
        // The world (or its route text) does not load.
        tx.send(Err("route_text \"Lake Loop\" was made for Testland (00000000000000ab), this world is Otherland".into()))
            .unwrap();
        let opened = finish_room_loads(
            &mut loads,
            &mut failed,
            &ServerConfig::default(),
            ocw_weather::real::Choice::default(),
            &mut 0,
        );
        assert!(opened.is_empty() && loads.is_empty());
        let e = error(&failed, "first");
        assert!(
            e.contains("did not load") && e.contains("made for Testland"),
            "{e}"
        );
        // A loading thread that ended without an answer.
        let (tx, rx) = std::sync::mpsc::channel::<Loaded>();
        drop(tx);
        loads.push((
            room(serde_json::json!({"id": "lost", "world": "testland"})),
            rx,
        ));
        finish_room_loads(
            &mut loads,
            &mut failed,
            &ServerConfig::default(),
            ocw_weather::real::Choice::default(),
            &mut 0,
        );
        assert!(error(&failed, "lost").contains("loading thread"));
        // In the status for the hosting service, never in the join info.
        let (_tx, rx) = std::sync::mpsc::channel();
        loads.push((
            room(serde_json::json!({"id": "loading", "world": "testland"})),
            rx,
        ));
        let statuses = room_statuses(&rooms, &loads, &failed);
        assert_eq!(
            statuses
                .iter()
                .filter(|s| s.state == RoomState::Failed)
                .count(),
            7
        );
        let joinable = join_rooms_of(&args, &statuses);
        assert_eq!(
            joinable.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["loading"]
        );
        // Asked for again: the failure is gone (here it fails anew, for
        // its own reason now: --max-rooms, as "loading" loads).
        open(
            room(serde_json::json!({"id": "both", "world": "testland"})),
            &mut rooms,
            &mut loads,
            &mut failed,
        );
        assert!(error(&failed, "both").contains("--max-rooms"), "{failed:?}");
        loads.clear();
        open(
            room(serde_json::json!({"id": "both", "world": "/nonexistent/testland.ocwpkg"})),
            &mut rooms,
            &mut loads,
            &mut failed,
        );
        assert!(
            !failed.iter().any(|(s, _)| s.id == "both"),
            "asked again: no longer failed ({failed:?})"
        );
        assert_eq!(loads.len(), 1, "loading anew");
        // Closed: gone from the status.
        apply_room_order(
            &args,
            RoomOrder::Close {
                id: "second".into(),
                reason: "over".into(),
            },
            &mut rooms,
            &mut loads,
            &mut failed,
            None,
            None,
        );
        assert!(!failed.iter().any(|(s, _)| s.id == "second"));
    }

    /// A hosted ride whose route is the host's uploaded GPX (a room's
    /// `route_text`, the ride of 2026-12-16): its join info and join link
    /// mark the route as the server's (`route_from_server`,
    /// `route-from-server=1`; the name a label, never looked up), and
    /// every Welcome carries the route's text – also without off-road
    /// parts – so the clients ride it.
    #[test]
    fn a_rooms_uploaded_route_is_the_servers_in_join_info_and_welcome() {
        use crate::rooms::RoomSpec;
        use ocw_protocol::v1::{self, client_message::Msg as C, server_message::Msg as S};
        use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
        let name = "A & B #2 + 50% – Ü";
        use std::sync::Arc;
        let net = Arc::new(
            ocw_world::RoadNetwork::new(RoadGraph {
                vertices: vec![[0.0, 0.0], [800.0, 0.0]],
                edges: vec![Edge {
                    id: EdgeId(9),
                    from: VertexId(0),
                    to: VertexId(1),
                    points: vec![[0.0, 0.0], [800.0, 0.0]],
                    class: RoadClass::Tertiary,
                    name: None,
                    width_m: 6.0,
                    bridge: false,
                    tunnel: false,
                    dead_end_m: None,
                    boundary: false,
                    oneway: Oneway::No,
                    bike: Default::default(),
                    osm_way: 1,
                    profile: Vec::new(),
                }],
                boundary_vertices: Default::default(),
            })
            .with_package_name("Testland"),
        );
        let text = format!(
            "ocw-graph-route 1\nname {name}\npackage Testland {:016x}\nedge 9 100 700\n",
            net.fingerprint()
        );
        let spec: RoomSpec = serde_json::from_value(serde_json::json!({
            "id": "ride-7", "title": "Ride 7", "world": "testland", "route_text": text,
        }))
        .unwrap();
        let spec = spec.checked().unwrap();
        let plan = crate::rooms::route_from_text(&text, &net).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Ok((
            Course::RouteRide {
                net: net.clone(),
                plan: Arc::new(plan),
            },
            v1::WorldChange {
                package_id: "testland".into(),
                route: name.into(),
                ..Default::default()
            },
            ocw_world::geo::Projection::local(47.141, 9.521),
        )))
        .unwrap();
        let mut loads: Vec<RoomLoad> = vec![(spec, rx)];
        let mut rooms = finish_room_loads(
            &mut loads,
            &mut Vec::new(),
            &ServerConfig::default(),
            ocw_weather::real::Choice::default(),
            &mut 0,
        );
        assert_eq!(rooms.len(), 1);
        let world = rooms[0].world.clone();
        assert!(world.route_from_server);
        assert_eq!(world.route.as_deref(), Some(name));
        let link = public_join_link(
            Some("ride.example.org"),
            47800,
            &"ab".repeat(32),
            &world,
            Some("ride-7"),
        )
        .unwrap();
        let parsed = ocw_protocol::join::JoinLink::parse(&link).unwrap();
        assert_eq!(parsed.route.as_deref(), Some(name), "{link}");
        assert!(parsed.route_from_server, "{link}");
        // The Welcome carries the route as the server rides it.
        let server = &mut rooms[0].server;
        let conn = server.connect();
        let hello = ocw_protocol::encode(&ocw_protocol::client_message(C::Hello(
            ocw_protocol::v1::Hello {
                protocol_version: ocw_protocol::PROTOCOL_VERSION,
                display_name: "Ada Rider".into(),
                route_tracks: true,
                takes_route_edges: true,
                ..Default::default()
            },
        )));
        let S::Welcome(w) = ocw_protocol::decode_server(&server.handle(conn, &hello)[0]).unwrap()
        else {
            panic!("expected welcome")
        };
        assert_eq!(w.graph_route, name);
        let (back, _) = ocw_world::GraphRoute::parse(&w.graph_route_text).unwrap();
        assert_eq!(back.name, name);
        assert!(back.resolve(&net).is_ok());
    }

    /// Spec 6.2 *Rooms*: a room with an organiser's race a few seconds
    /// ahead, opened as the game loop opens it (`finish_room_loads`):
    /// the countdown starts 5 s before GO, GO is at the start time, the
    /// field is locked (a rider can neither start nor cancel an event),
    /// the organiser's account – only it – is the host, and once the race
    /// is over its results are in the room's status with the accounts.
    /// The wall clock is the test's.
    #[test]
    fn a_rooms_scheduled_race_counts_down_runs_locked_and_reports_results() {
        use crate::rooms::{RoomEventState, RoomSpec};
        use crate::scheduled::test_riders::{ask, join, verifier};
        use ocw_protocol::v1::event_request::Req;
        const T0_MS: i64 = 1_800_000_000_000;
        let start_s = T0_MS / 1000 + 8;
        let spec: RoomSpec = serde_json::from_value(serde_json::json!({
            "id": "evening-race",
            "title": "Evening race",
            "world": "testland",
            "route": "Test Loop",
            "organiser": "acc-ada-rider",
            "time_of_day": 19.0,
            "event": {
                "kind": "race",
                "start_unix_s": start_s,
                "pen_s": 0,
                "length_m": 150,
                "bots": 2,
                "time_limit_s": 30,
                "collisions": "off"
            }
        }))
        .unwrap();
        let spec = spec.checked().unwrap();
        let base = ServerConfig {
            auth: Some(verifier()),
            ..Default::default()
        };
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Ok((
            Course::Route(Route::test_loop()),
            ocw_protocol::v1::WorldChange::default(),
            ocw_world::geo::Projection::local(47.141, 9.521),
        )))
        .unwrap();
        let mut loads: Vec<RoomLoad> = vec![(spec, rx)];
        let mut opened = 0;
        let mut rooms = finish_room_loads(
            &mut loads,
            &mut Vec::new(),
            &base,
            ocw_weather::real::Choice::default(),
            &mut opened,
        );
        assert_eq!(rooms.len(), 1);
        let status = |rooms: &[Room]| room_statuses(rooms, &[], &[]).remove(0).event.unwrap();
        assert_eq!(status(&rooms).state, RoomEventState::Scheduled);
        assert_eq!(status(&rooms).start_unix_s, start_s);
        let s = &mut rooms[0].server;
        let (bea, bea_id) = join(s, "Bea Climber", Some("acc-bea-climber"));
        let (ada, ada_id) = join(s, "Ada Rider", Some("acc-ada-rider"));
        let (cy, _) = join(s, "Cy Sprinter", None);
        assert_eq!(s.host(), Some(ada_id), "the organiser, not the first rider");
        assert_ne!(s.host(), Some(bea_id));
        // The room's time of day: 19:00 at the place.
        let zone = ocw_sky::zone::Zone::get(&ocw_sky::zone::zone_for(47.141, 9.521)).unwrap();
        let hour = zone.local(s.clock.now(s.session_time_s())).seconds_of_day() / 3600;
        assert_eq!(hour, 19);
        let race = ocw_protocol::event_start(
            &ocw_sim::EventSpec::Race {
                laps: None,
                length_m: Some(400.0),
            },
            None,
        );
        let (ok, msg) = ask(s, bea, Req::Start(race.clone()));
        assert!(!ok && msg.contains("organizer"), "before: {msg}");
        let mut now = T0_MS;
        let (mut countdown_at, mut go_at) = (None, None);
        let mut checked_lock = false;
        for _ in 0..20_000 {
            rooms[0].server.poll_scheduled_event(now);
            rooms[0].server.tick();
            let st = status(&rooms);
            match st.state {
                RoomEventState::Countdown if countdown_at.is_none() => countdown_at = Some(now),
                RoomEventState::Running if go_at.is_none() => go_at = Some(now),
                RoomEventState::Finished => break,
                _ => {}
            }
            if countdown_at.is_some() && !checked_lock {
                checked_lock = true;
                let s = &mut rooms[0].server;
                for c in [bea, cy] {
                    let (ok, msg) = ask(s, c, Req::Start(race.clone()));
                    assert!(!ok && msg.contains("organizer"), "{msg}");
                    let (ok, msg) = ask(s, c, Req::Cancel(true));
                    assert!(!ok && msg.contains("organizer"), "{msg}");
                }
            }
            now += 20;
        }
        let (countdown_at, go_at) = (countdown_at.unwrap(), go_at.unwrap());
        assert_eq!(
            countdown_at,
            start_s * 1000 - 5_000,
            "the countdown: 5 s before"
        );
        assert!(
            (go_at - start_s * 1000).abs() <= 40,
            "GO at the start time: {} ms off",
            go_at - start_s * 1000
        );
        let st = status(&rooms);
        assert_eq!(st.state, RoomEventState::Finished, "{st:?}");
        assert_eq!(st.finished_at_unix_s, Some(now / 1000));
        let r = &st.results;
        eprintln!(
            "countdown at GO-{} ms, GO {} ms off, finished {} s after GO, results: {:?}",
            start_s * 1000 - countdown_at,
            go_at - start_s * 1000,
            (now - start_s * 1000) / 1000,
            r.iter()
                .map(|x| (x.place, x.name.as_str(), x.sub.as_deref(), x.time_s, x.dnf))
                .collect::<Vec<_>>()
        );
        assert_eq!(r.len(), 5, "three riders and two bots");
        assert_eq!(
            r.iter().map(|x| x.place).collect::<Vec<_>>(),
            vec![1, 2, 3, 4, 5]
        );
        let ada_r = r.iter().find(|x| x.name == "Ada Rider").unwrap();
        assert_eq!(ada_r.sub.as_deref(), Some("acc-ada-rider"));
        assert!(!ada_r.bot);
        let bea_r = r.iter().find(|x| x.name == "Bea Climber").unwrap();
        assert_eq!(bea_r.sub.as_deref(), Some("acc-bea-climber"));
        let cy_r = r.iter().find(|x| x.name == "Cy Sprinter").unwrap();
        assert_eq!(cy_r.sub, None, "anonymous");
        // The bots rode it; the riders who did not pedal are over the
        // time limit.
        let bots: Vec<_> = r.iter().filter(|x| x.bot).collect();
        assert_eq!(bots.len(), 2);
        assert!(
            bots.iter()
                .all(|b| b.time_s.is_some() && !b.dnf && b.place <= 2)
        );
        for x in [ada_r, bea_r, cy_r] {
            assert!(x.dnf && x.time_s.is_none(), "{x:?}");
            assert_eq!(x.dnf_reason.as_deref(), Some("over the time limit"));
        }
        // The organiser may start another event afterwards; the results stay.
        let (ok, msg) = ask(&mut rooms[0].server, ada, Req::Start(race));
        assert!(ok, "{msg}");
        rooms[0].server.poll_scheduled_event(now + 1000);
        assert_eq!(status(&rooms).results.len(), 5);
        assert_eq!(status(&rooms).state, RoomEventState::Finished);
    }

    /// Spec 4.7.4 *The game server follows the newest world version*,
    /// stage 1, where the riders see it – the rooms the game loop opens
    /// and their join info: a server started on a grid's `latest` opens
    /// room A on version 1; `latest` moves to version 2 and room B opens
    /// on it while A keeps version 1 (its status: a newer version known);
    /// a version 3 whose root's signature fails is ignored and room C
    /// opens on version 2, the last good one. Made-up grid and keys.
    #[test]
    fn rooms_open_on_the_newest_world_version_and_keep_it() {
        use crate::latest::LatestGrid;
        use crate::rooms::{RoomOrder, RoomSpec};
        use ocw_world::grid::root;
        use ocw_world::manifest::{RootKeyPair, SigningKeyPair};
        let tmp = tempfile::tempdir().unwrap();
        let grid = tmp.path().join("files").join("worlds").join("grid");
        let now = crate::unix_now_ms() / 1000;
        let rk = RootKeyPair::from_seed("Fictional test root", [71; 32]);
        let s = [72; 32];
        let cert = rk.certify(
            "fictional grid signing",
            SigningKeyPair::public_key_of(s),
            now - 3600,
            now + 86_400,
        );
        let key = SigningKeyPair::new(s, cert).unwrap();
        let trusted = tmp.path().join("fictional-root.pub.json");
        std::fs::write(&trusted, rk.public().to_json()).unwrap();
        // publish-grid's layout: the version's folder, then `latest`.
        let publish = |v: &str, tamper: bool| {
            let (index_file, _) = ocw_worldstore::stream::made_up::write_grid(&grid, v, 500.0, 1);
            let index = ocw_world::grid::files::GridIndex::parse(
                &std::fs::read_to_string(index_file).unwrap(),
            )
            .unwrap();
            let built = root::build(Some(&index), None, v, now).unwrap();
            for (path, bytes) in &built.files {
                let p = grid.join(v).join(path);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, bytes).unwrap();
            }
            let mut json = root::to_signed_json(&built.root, &key);
            if tamper {
                let t = json.replacen(
                    &format!("\"created_unix_s\": {now}"),
                    &format!("\"created_unix_s\": {}", now - 1),
                    1,
                );
                assert_ne!(t, json, "one signed field changed");
                json = t;
            }
            std::fs::write(grid.join(v).join(root::ROOT_FILE), json).unwrap();
            std::fs::write(grid.join(root::LATEST_FILE), format!("{v}\n")).unwrap();
        };
        // A far-view-only version (spec 10.68): a signed root without zones.
        let publish_far = |v: &str| {
            let built = root::build(None, None, v, now + 5).unwrap();
            std::fs::create_dir_all(grid.join(v)).unwrap();
            std::fs::write(
                grid.join(v).join(root::ROOT_FILE),
                root::to_signed_json(&built.root, &key),
            )
            .unwrap();
            std::fs::write(grid.join(root::LATEST_FILE), format!("{v}\n")).unwrap();
        };
        publish("fictional-20261201", false);
        let latest = format!("{}", grid.join(root::LATEST_FILE).display());
        let args = Args::try_parse_from([
            "ocw-server",
            "--world",
            &latest,
            "--trust-root",
            &trusted.display().to_string(),
            "--world-manifest-url",
            "https://files.example.org/worlds/grid/<grid-version>/root.json",
        ])
        .unwrap();
        let mut follow = LatestGrid::of(&latest).expect("the server follows latest");
        let (mut rooms, mut loads, mut failed) = (Vec::<Room>::new(), Vec::new(), Vec::new());
        let mut opened = 0;
        let mut open = |world: &str, id: &str, rooms: &mut Vec<Room>, follow: &mut LatestGrid| {
            let spec: RoomSpec =
                serde_json::from_value(serde_json::json!({"id": id, "title": id, "world": world}))
                    .unwrap();
            apply_room_order(
                &args,
                RoomOrder::Open(spec),
                rooms,
                &mut loads,
                &mut failed,
                None,
                Some(follow),
            );
            let t0 = Instant::now();
            while !loads.is_empty() {
                assert!(t0.elapsed() < Duration::from_secs(120), "room {id} loads");
                rooms.extend(finish_room_loads(
                    &mut loads,
                    &mut failed,
                    &ServerConfig::default(),
                    ocw_weather::real::Choice::default(),
                    &mut opened,
                ));
                thread::sleep(Duration::from_millis(20));
            }
            assert!(failed.is_empty(), "{failed:?}");
            for r in rooms.iter_mut() {
                r.world.note_newest(Some(follow));
            }
        };
        let version = |rooms: &[Room], id: &str| {
            let r = rooms.iter().find(|r| r.spec.id == id).expect("open");
            (
                r.world.grid_version.clone().unwrap(),
                r.world.newer_grid_version().map(str::to_owned),
            )
        };
        // Room A on version 1 (by `latest` named; the server's own world).
        open(&latest, "room-a", &mut rooms, &mut follow);
        assert_eq!(
            version(&rooms, "room-a"),
            ("fictional-20261201".into(), None)
        );
        // `latest` moves on: room B (`latest` with its zone) opens on
        // version 2, room A keeps version 1.
        publish("fictional-20261202", false);
        open(&format!("{latest}#32N"), "room-b", &mut rooms, &mut follow);
        assert_eq!(
            version(&rooms, "room-b"),
            ("fictional-20261202".into(), None)
        );
        assert_eq!(
            version(&rooms, "room-a"),
            (
                "fictional-20261201".into(),
                Some("fictional-20261202".into())
            )
        );
        // A version whose root's signature fails: ignored, room C opens on
        // the last good version.
        publish("fictional-20261203", true);
        open(&latest, "room-c", &mut rooms, &mut follow);
        assert_eq!(
            version(&rooms, "room-c"),
            ("fictional-20261202".into(), None)
        );
        assert_eq!(follow.newest().unwrap().version, "fictional-20261202");
        // A newest version without the zone: ignored too, room D opens on
        // the last good version and nothing fails.
        publish_far("fictional-20261204");
        open(&format!("{latest}#32N"), "room-d", &mut rooms, &mut follow);
        assert_eq!(
            version(&rooms, "room-d"),
            ("fictional-20261202".into(), None)
        );
        assert_eq!(follow.newest().unwrap().version, "fictional-20261202");
        // Started when `latest` names it: the newest version with the zone
        // is chosen, not the zone-less one.
        let mut fresh = LatestGrid::of(&latest).unwrap();
        let o = load_options(&args).unwrap();
        let r = fresh
            .resolve(Some(&format!("{latest}#32N")), &o.trust, o.now_unix_s)
            .unwrap();
        assert_eq!(r.known.version, "fictional-20261202", "{}", r.spec);
        // No version has the zone: a clear error.
        let mut none = LatestGrid::of(&latest).unwrap();
        let e = none
            .resolve(Some(&format!("{latest}#33N")), &o.trust, o.now_unix_s)
            .unwrap_err();
        assert!(e.contains("zone 33N"), "{e}");
        // The status (the hosting service's page) and the join info: each
        // room's own version, its root and its manifest.
        let statuses = room_statuses(&rooms, &[], &[]);
        let listed = join_rooms_of(&args, &statuses);
        let in_list = |id: &str| {
            listed
                .iter()
                .find(|r| r.id == id)
                .and_then(|r| r.world_grid_version.clone())
        };
        assert_eq!(in_list("room-a").as_deref(), Some("fictional-20261201"));
        assert_eq!(in_list("room-c").as_deref(), Some("fictional-20261202"));
        let status_a = statuses.iter().find(|s| s.spec.id == "room-a").unwrap();
        assert_eq!(
            status_a.world.as_ref().unwrap().newer_grid_version(),
            Some("fictional-20261202")
        );
        let identity = ServerIdentity::self_signed().unwrap();
        let net = NetServer::bind("127.0.0.1:0".parse().unwrap(), &identity).unwrap();
        for (id, v) in [
            ("room-a", "fictional-20261201"),
            ("room-b", "fictional-20261202"),
            ("room-c", "fictional-20261202"),
        ] {
            let r = rooms.iter().find(|r| r.spec.id == id).unwrap();
            let info = join_info(&args, &net, &r.world, Some(id));
            assert_eq!(info.world_grid_version.as_deref(), Some(v), "{id}");
            assert_eq!(
                info.world_manifest.as_deref(),
                Some(format!("https://files.example.org/worlds/grid/{v}/root.json").as_str()),
                "{id}"
            );
            let root_sha = ocw_world::manifest::sha256(
                &std::fs::read(grid.join(v).join(root::ROOT_FILE)).unwrap(),
            );
            assert_eq!(
                info.world_sha256.as_deref(),
                Some(root_sha.to_string().as_str()),
                "{id}: the room's root"
            );
        }
        net.shutdown();
    }

    /// Spec 4.7.5 *E4d – built*: a server on the earth root – two rooms
    /// at two places of the one earth (Vaduz, Andorra la Vella), each
    /// opened on the version `earth/latest` names, pinned (version and
    /// root SHA-256) and named in its join info (`earth_version`,
    /// `earth_root_sha256`, `earth_root`, its own `start`, no
    /// `world_grid_version`) and its Welcome (`WorldGridId` with `earth`);
    /// a newer earth published meanwhile: the running rooms keep their
    /// pin, a room opened after takes the new one; an app that does not
    /// ride the earth root (up to 0.2.14) is refused with "please update".
    /// Made-up earth and keys.
    #[test]
    fn rooms_ride_one_earth_at_two_places_and_keep_their_pin() {
        use crate::rooms::{RoomOrder, RoomSpec};
        use ocw_protocol::v1::{client_message::Msg as C, server_message::Msg as S};
        use ocw_worldstore::stream::made_up::earth as made_up;
        let tmp = tempfile::tempdir().unwrap();
        let earth = tmp.path().join("files").join("worlds").join("earth");
        let now = crate::unix_now_ms() / 1000;
        made_up::merge(&earth, "vaduz", &made_up::vaduz(), now);
        let (v2, sha2) = made_up::merge(&earth, "andorra", &made_up::andorra(), now + 1);
        let trusted = tmp.path().join("fictional-earth-root.pub.json");
        std::fs::write(&trusted, made_up::root_key().public().to_json()).unwrap();
        let vaduz = made_up::on_road(&made_up::vaduz(), 3000.0);
        let andorra = made_up::on_road(&made_up::andorra(), 4000.0);
        let main_spec = format!(
            "{}/latest{}",
            earth.display(),
            ocw_worldstore::stream::grid::start_suffix(vaduz.0, vaduz.1)
        );
        let args = Args::try_parse_from([
            "ocw-server",
            "--world",
            &main_spec,
            "--trust-root",
            &trusted.display().to_string(),
            "--earth-root-url",
            "https://files.example.org/worlds/earth/root.json",
            "--world-manifest-url",
            "https://files.example.org/worlds/grid/<grid-version>/root.json",
        ])
        .unwrap();
        let mut follow = crate::latest::LatestGrid::of(&main_spec).expect("the earth is followed");
        assert!(follow.is_earth());
        let (mut rooms, mut loads, mut failed) = (Vec::<Room>::new(), Vec::new(), Vec::new());
        let mut opened = 0;
        let mut open = |id: &str,
                        at: (f64, f64),
                        place: &str,
                        rooms: &mut Vec<Room>,
                        follow: &mut crate::latest::LatestGrid| {
            let spec: RoomSpec = serde_json::from_value(serde_json::json!({
                "id": id, "title": id, "world": "",
                "start": {"lat": at.0, "lon": at.1, "name": place},
            }))
            .unwrap();
            apply_room_order(
                &args,
                RoomOrder::Open(spec),
                rooms,
                &mut loads,
                &mut failed,
                None,
                Some(follow),
            );
            let t0 = Instant::now();
            while !loads.is_empty() {
                assert!(t0.elapsed() < Duration::from_secs(120), "room {id} loads");
                rooms.extend(finish_room_loads(
                    &mut loads,
                    &mut failed,
                    &ServerConfig::default(),
                    ocw_weather::real::Choice::default(),
                    &mut opened,
                ));
                thread::sleep(Duration::from_millis(20));
            }
            assert!(failed.is_empty(), "{failed:?}");
        };
        open("vaduz-morning", vaduz, "Vaduz", &mut rooms, &mut follow);
        open(
            "andorra-climb",
            andorra,
            "Andorra la Vella",
            &mut rooms,
            &mut follow,
        );
        // A newer earth (a third place merged): published mid-session.
        let tenerife = made_up::strip_at(
            "Made-up Tenerife strip",
            ocw_world::geo::UtmFrame {
                zone: ocw_world::geo::UtmZone::new(28, false).unwrap(),
                easting0: 340_000.0,
                northing0: 3_130_000.0,
            },
            "Atlantic/Canary",
        );
        let (v3, sha3) = made_up::merge(&earth, "tenerife", &tenerife, now + 2);
        assert_ne!(v3, v2);
        open("vaduz-evening", vaduz, "Vaduz", &mut rooms, &mut follow);
        let identity = ServerIdentity::self_signed().unwrap();
        let net = NetServer::bind("127.0.0.1:0".parse().unwrap(), &identity).unwrap();
        let near = |a: (f64, f64), b: (f64, f64)| {
            let dy = (a.0 - b.0) * 111_000.0;
            let dx = (a.1 - b.1) * 111_000.0 * a.0.to_radians().cos();
            (dx * dx + dy * dy).sqrt()
        };
        for (id, at, v, sha, zone) in [
            ("vaduz-morning", vaduz, &v2, sha2, "32N"),
            ("andorra-climb", andorra, &v2, sha2, "31N"),
            ("vaduz-evening", vaduz, &v3, sha3, "32N"),
        ] {
            let r = rooms.iter_mut().find(|r| r.spec.id == id).unwrap();
            // The join info: the pin, where the earth is, the room's start.
            let info = join_info(&args, &net, &r.world, Some(id));
            assert_eq!(info.earth_version.as_deref(), Some(v.as_str()), "{id}");
            assert_eq!(
                info.earth_root_sha256.as_deref(),
                Some(sha.to_string().as_str()),
                "{id}"
            );
            assert_eq!(
                info.earth_root.as_deref(),
                Some("https://files.example.org/worlds/earth/root.json")
            );
            assert_eq!(info.world_grid_version, None, "{id}: never a grid version");
            assert_eq!(info.world_manifest, None, "{id}");
            let start = info.start.clone().expect("a start");
            assert!(
                near((start.lat, start.lon), at) < 50.0,
                "{id}: {start:?} vs {at:?}"
            );
            // What the app reads from it: the version's file at the start.
            let text = serde_json::to_string(&info).unwrap();
            let theirs: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(theirs["earth_version"], v.as_str());
            // The Welcome: the earth version, its root, the start's zone.
            let conn = r.server.connect();
            let hello = |rides_earth: bool| {
                ocw_protocol::encode(&ocw_protocol::client_message(C::Hello(
                    ocw_protocol::v1::Hello {
                        protocol_version: ocw_protocol::PROTOCOL_VERSION,
                        display_name: "Ada Rider".into(),
                        route_tracks: true,
                        takes_route_edges: true,
                        rides_earth,
                        ..Default::default()
                    },
                )))
            };
            let reply = r.server.handle(conn, &hello(true));
            let Ok(S::Welcome(w)) = ocw_protocol::decode_server(&reply[0]) else {
                panic!("{id}: welcomed");
            };
            let g = w.world_grid.expect("the earth version");
            assert!(g.earth, "{id}");
            assert_eq!(g.version, *v, "{id}");
            assert_eq!(g.root_sha256, sha.0.to_vec(), "{id}");
            assert_eq!(g.zone, zone, "{id}");
            assert!(!g.blocks.is_empty(), "{id}");
            // An app up to 0.2.14: refused, told to update.
            let old = r.server.connect();
            let reply = r.server.handle(old, &hello(false));
            let Ok(S::Reject(rej)) = ocw_protocol::decode_server(&reply[0]) else {
                panic!("{id}: an old app is refused");
            };
            assert_eq!(rej.reason, ocw_server::earth_refused());
            assert!(
                rej.reason.contains("0.2.15 or newer – please update"),
                "{}",
                rej.reason
            );
        }
        // The main join info lists each room with its pin.
        let statuses = room_statuses(&rooms, &[], &[]);
        let listed = join_rooms_of(&args, &statuses);
        let pin = |id: &str| {
            let r = listed.iter().find(|r| r.id == id).unwrap();
            (
                r.earth_version.clone(),
                r.world_grid_version.clone(),
                r.start.is_some(),
            )
        };
        assert_eq!(pin("vaduz-morning"), (Some(v2.clone()), None, true));
        assert_eq!(pin("andorra-climb"), (Some(v2.clone()), None, true));
        assert_eq!(pin("vaduz-evening"), (Some(v3.clone()), None, true));
        net.shutdown();
    }
}
