//! Ride → Join on the desktop (spec §3.2.1 *Join*, §6.2 *Join links*):
//! joining a shared ride at runtime.
//!
//! 1. `join LINK` (the menu's Join, the console, `--join`) validates the
//!    link (`ocw_client::join::JoinFlow`) and opens a connection in the
//!    background – native QUIC for `ocw://`, WebTransport for `https://` –
//!    with the rider's hello *without* a world, so the server answers
//!    with its `Welcome` whatever it rides. The current ride goes on.
//! 2. The `Welcome` names the course: a test route, or a world package's
//!    road graph (its name and graph fingerprint) with a route or free
//!    ride. The package is looked up among the installed worlds; missing,
//!    it is **streamed** with `worlds.streaming` on (the default, spec
//!    4.7.4 Q4 (a)) from the manifest the public join found
//!    ([`StreamJoin`]) or the link's `world=` manifest URL – the ride
//!    starts once the first 5 km are in the disk cache, as `--world URL`;
//!    else the join fails with what to install (`--fetch-world URL`). A
//!    user key nobody here trusts asks first (the trust dialog,
//!    `join.continue` / `join.cancel`).
//! 3. The course is loaded like any ride switch (`super::start_load`);
//!    its road graph must be the server's. Then the session switches in
//!    one frame: the probe connection becomes the ride's link
//!    (`connection::PendingLink`) and what it received so far goes to the
//!    new client first (`connection::Replay`; a second hello would be
//!    ignored by the server).
//!
//! Any failure – the 10 s timeout, a certificate that is not the link's,
//! a refusal (sign-in: Settings → Account), a missing or other world –
//! keeps the current ride and is shown on the Join page. `leave` rides
//! on alone on the same world and route ([`super::restart_alone`]).

use bevy::prelude::*;
use ocw_client::join::{JoinFailure, JoinState, Replay, ServerCourse};
use ocw_protocol::join::{JoinLink, LinkTransport};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_server::net::{LinkStatus, NetClient};
use ocw_ui::join::{JoinHooks, JoinUi};

use super::choice::{RideChoice, WorldMode};
use super::{Follow, RideCatalog, Then};
use crate::Args;
use crate::connection::{PendingLink, ServerLink};

/// The manifest URL the join streams the server's world from when it is
/// not installed (spec 4.7.4 Q4 (a)): set by the public join
/// (`super::public`, the join info's `world_manifest`, the catalogue's or
/// the mirror's), taken by the course choice.
#[derive(Resource, Debug, Clone, PartialEq, Eq)]
pub struct StreamJoin(pub String);

/// `worlds.streaming` (default on; tests without settings: on).
pub fn streaming_on(world: &World) -> bool {
    world
        .get_resource::<ocw_ui::settings::UserSettings>()
        .is_none_or(|s| s.value(ocw_client::public::STREAMING).to_string() != "off")
}

/// The join in progress: its connection and what it received.
#[derive(Resource)]
pub struct Probe {
    client: std::sync::Mutex<NetClient>,
    replay: Replay,
    link: JoinLink,
    /// The course, once the server's `Welcome` came.
    course: Option<ServerCourse>,
    /// The ride chosen for it, waiting for the trust dialog.
    waiting: Option<RideChoice>,
    /// The hello it sent, and the connections opened so far with when
    /// the last one was (a handshake without an answer is tried again on
    /// a new UDP flow, [`HANDSHAKE_RETRY_S`]).
    hello: Vec<u8>,
    flows: (u32, f64),
}

/// After how many seconds still without a handshake a join opens a new
/// connection (a new UDP port, so a new flow): on some hostings a new flow
/// is now and then lost before it reaches the machine while the next one gets
/// through, and QUIC's own retransmissions stay on the lost flow (the
/// browser does the same, `netconn::handshake_retry_s`; spec 6.2 *Rejoin*,
/// the "cannot reconnect" of 2026-11-29).
pub const HANDSHAKE_RETRY_S: [f64; 3] = [3.0, 6.0, 10.0];

pub fn build(app: &mut App) {
    // The recent servers: `ocw.toml [servers]` (spec 3.2.4 Q5; the old
    // `joins.txt` is migrated into it). Tests keep no list (no files
    // outside their directories).
    let store = app
        .world()
        .get_resource::<crate::config::ConfigFiles>()
        .filter(|_| !cfg!(test))
        .map(|f| {
            Box::new(crate::config::ServersStore(f.section("servers")))
                as Box<dyn ocw_ui::settings::TextStore>
        });
    app.insert_resource(JoinUi::load(store))
        .insert_resource(JoinHooks {
            connect,
            cancel,
            leave,
            paste: |_| clipboard_text(),
            public: super::public::start,
        })
        .add_systems(Update, pump);
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("join.continue")
            .about("Go on joining after the trust dialog (the server's world key)"),
        |world, _| {
            let choice = world
                .get_resource_mut::<Probe>()
                .and_then(|mut p| p.waiting.take())
                .ok_or("no join is waiting")?;
            load(world, choice)
        },
    ));
}

/// The clipboard's text (Ctrl+V, *Paste link*).
pub fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

/// Puts `text` on the clipboard (Copy link).
pub fn set_clipboard(text: &str) -> Result<(), String> {
    arboard::Clipboard::new()
        .and_then(|mut c| c.set_text(text.to_owned()))
        .map_err(|e| format!("no clipboard here: {e}"))
}

fn connect(world: &mut World, link: JoinLink) -> Result<String, String> {
    if world.contains_resource::<super::host::Hosting>() {
        return Err("you host a shared ride: stop hosting before joining another".into());
    }
    if world.resource::<super::Pending>().0.is_some() {
        return Err("a ride is being loaded; join when it is ready".into());
    }
    let client = crate::reconnect::open(&link)?;
    world.remove_resource::<super::again::JoinedPublic>();
    // With this server's last rejoin token (spec 6.2 *Rejoin*): a stale
    // connection of this rider is taken over instead of holding its name.
    let hello = crate::connection::rider_hello(world);
    let hello = crate::reconnect::with_token(world, &link.server_spec(), hello);
    let hello = crate::reconnect::with_room(&link, hello);
    client.send(hello.clone());
    let now = world
        .get_resource::<Time>()
        .map_or(0.0, |t| t.elapsed_secs_f64());
    let msg = format!(
        "game server: connecting to {} ({}) …",
        link.server_spec(),
        match link.transport {
            LinkTransport::Quic => "UDP/QUIC",
            LinkTransport::WebTransport => "UDP/WebTransport",
        }
    );
    info!("{msg}");
    world.insert_resource(Probe {
        client: std::sync::Mutex::new(client),
        replay: Replay::default(),
        link,
        course: None,
        waiting: None,
        hello,
        flows: (1, now),
    });
    Ok(msg)
}

fn cancel(world: &mut World) {
    world.remove_resource::<StreamJoin>();
    if let Some(p) = world.remove_resource::<Probe>()
        && let Ok(c) = p.client.into_inner()
    {
        c.close();
    }
}

/// How the log line of a rider who left the shared ride begins (the kiosk
/// scripts read it: that app is not joined again, `ocw-kiosk.sh`).
pub(super) const LEFT_MARK: &str = "left the shared ride: ";

fn leave(world: &mut World) -> Result<String, String> {
    if world.resource::<Args>().server.is_none() {
        return Err("not in a shared ride".into());
    }
    // Out of the start room: back there (spec 3.2.8). Any other start – a
    // kiosk – rides on alone.
    if ocw_ui::room::from_room(world) {
        let how = super::room::ToRoom {
            left: true,
            ..Default::default()
        };
        super::room::to_room(world, how);
        return Ok("leaving the shared ride".into());
    }
    super::restart_alone(world);
    let msg = format!("{LEFT_MARK}riding on alone");
    info!("{msg}");
    Ok(msg)
}

/// Ends the join with `why` (the ride goes on).
fn fail(world: &mut World, why: JoinFailure) {
    cancel(world);
    let msg = why.message();
    warn!("join failed: {msg}");
    if ocw_ui::room::in_room(world) {
        // The server went while the course loads: its load ends with the
        // join, or the strip would lie over the reason.
        super::room::drop_load(world, super::Then::Join);
        ocw_ui::room::failed(world, msg.clone());
    }
    world.resource_mut::<JoinUi>().info.flow.fail(why);
    world
        .resource_mut::<ConsoleState>()
        .print(format!("game server: not joined: {msg}"));
}

/// A join that timed out, in detail for the log (spec 6.2 *Rejoin*: the
/// user's "no answer within 10 s" while a bot reached the same server in
/// 11 ms, 2026-11-29): the address it resolved to, its family and port,
/// whether anything came back (the QUIC handshake) and how many
/// connections (UDP flows) were tried.
fn log_timeout(world: &mut World) {
    let p = world.resource::<Probe>();
    let link = p.link.clone();
    let handshake = p.client.lock().expect("not poisoned").status();
    let flows = p.flows.0;
    let (transport, port_hint) = match link.transport {
        LinkTransport::Quic => ("UDP/QUIC", "UDP"),
        LinkTransport::WebTransport => ("UDP/WebTransport (HTTP/3)", "UDP"),
    };
    let resolved = match link.transport {
        LinkTransport::Quic => ocw_server::net::resolve(&link.server_spec()).map(|(a, _)| a),
        LinkTransport::WebTransport => {
            ocw_server::net::webtransport::resolve_url(&link.web_url()).map(|(_, a)| a)
        }
    };
    let (addr, family, port) = match &resolved {
        Ok(a) => (
            a.to_string(),
            if a.is_ipv4() { "IPv4" } else { "IPv6" },
            a.port(),
        ),
        Err(e) => (format!("not resolved ({e})"), "-", 0),
    };
    let what = match handshake {
        LinkStatus::Connecting => format!(
            "no packet came back from the server (the handshake got no answer on {flows} connection(s)) – {port_hint} {port} may be blocked on your network, or the server is down"
        ),
        LinkStatus::Connected { .. } => {
            "the server answered the handshake but sent no Welcome (its game loop may be busy)"
                .into()
        }
        LinkStatus::Closed(r) => format!("the connection ended: {r}"),
    };
    let line = format!(
        "game server: no answer from {} within {:.0} s: {what} (resolved to {addr}, {family}, {transport})",
        link.server_spec(),
        ocw_client::join::CONNECT_TIMEOUT_S
    );
    warn!("{line}");
    world.resource_mut::<ConsoleState>().print(line);
}

/// Each frame: the probe's messages, its state, the timeout.
fn pump(world: &mut World) {
    if !world.contains_resource::<Probe>() {
        return;
    }
    let now = world
        .get_resource::<Time>()
        .map_or(0.0, |t| t.elapsed_secs_f64());
    if world.resource_mut::<JoinUi>().info.flow.tick(now) {
        log_timeout(world);
        let why = JoinFailure::Timeout;
        fail(world, why);
        return;
    }
    let (messages, status) = {
        let p = world.resource::<Probe>();
        let c = p.client.lock().expect("not poisoned");
        (c.receive(), c.status())
    };
    // No handshake yet: a new flow (the old connection is dropped off the
    // frame).
    if status == LinkStatus::Connecting {
        let (n, since) = world.resource::<Probe>().flows;
        if HANDSHAKE_RETRY_S
            .get(n as usize - 1)
            .is_some_and(|wait| now - since >= *wait)
        {
            let link = world.resource::<Probe>().link.clone();
            if let Ok(fresh) = crate::reconnect::open(&link) {
                info!(
                    attempt = n + 1,
                    "join: no handshake yet, trying again on a new connection"
                );
                let mut p = world.resource_mut::<Probe>();
                fresh.send(p.hello.clone());
                let old = std::mem::replace(p.client.get_mut().expect("not poisoned"), fresh);
                let _ = std::thread::Builder::new()
                    .name("ocw-old-probe".into())
                    .spawn(move || drop(old));
                p.flows = (n + 1, now);
            }
        }
    }
    let mut learned = None;
    for bytes in messages {
        if let Some(course) = world.resource_mut::<JoinUi>().info.flow.on_message(&bytes) {
            learned = Some(course);
        }
        world.resource_mut::<Probe>().replay.push(bytes);
    }
    if let JoinState::Failed { why, .. } = &world.resource::<JoinUi>().info.flow.state {
        let why = why.clone();
        fail(world, why);
        return;
    }
    if let LinkStatus::Closed(reason) = status {
        world.resource_mut::<JoinUi>().info.flow.on_closed(&reason);
        let why = match &world.resource::<JoinUi>().info.flow.state {
            JoinState::Failed { why, .. } => why.clone(),
            _ => JoinFailure::Closed(reason),
        };
        fail(world, why);
        return;
    }
    if let Some(course) = learned {
        info!(course = %course.describe(), "the server's course");
        world.resource_mut::<Probe>().course = Some(course.clone());
        match course_choice(world, &course) {
            Ok(choice) => {
                if let Err(e) = consent_then_load(world, choice) {
                    fail(world, JoinFailure::Load(e));
                }
            }
            Err(why) => fail(world, why),
        }
    }
}

/// The local ride for the server's course.
fn course_choice(world: &mut World, course: &ServerCourse) -> Result<RideChoice, JoinFailure> {
    let link = world.resource::<Probe>().link.clone();
    course_choice_for(world, &link, course)
}

/// [`course_choice`] for `link`.
pub(super) fn course_choice_for(
    world: &mut World,
    link: &JoinLink,
    course: &ServerCourse,
) -> Result<RideChoice, JoinFailure> {
    let found_stream = world.remove_resource::<StreamJoin>().map(|s| s.0);
    let Some((name, _)) = &course.world else {
        let test = super::choice::TEST_ROUTES
            .iter()
            .find(|r| super::setup::test_route(r).is_some_and(|t| t.id() == course.route_id));
        return match test {
            Some(r) => Ok(RideChoice::TestRoute((*r).to_owned())),
            // The server sent the route (a GPX outside every world, spec
            // 2.2.1 *Off-road parts of a route*): ridden from its text.
            None if !course.route_file_text.is_empty() => {
                save_joined_route(world, &course.route_id, &course.route_file_text)
                    .map(RideChoice::RouteFile)
                    .map_err(JoinFailure::Load)
            }
            None => Err(JoinFailure::WorldMissing(format!(
                "the server rides the route file {:?}, which this app cannot fetch; start with the same file: ocw-desktop --route-file FILE --join LINK",
                course.route_id
            ))),
        };
    };
    // A grid world (spec 4.7.4 *The join of a grid world*): no package
    // to look up – the grid loaded here if it is the server's version,
    // else streamed from its files site.
    if let Some(grid) = &course.grid {
        let mode = course_mode(world, course)?;
        return grid_choice(world, link, name, grid, found_stream, mode);
    }
    super::refresh_catalog(world);
    let worlds = world.resource::<RideCatalog>().0.worlds.clone();
    let wanted = link.world_id();
    let candidates: Vec<_> = worlds
        .iter()
        .flat_map(ocw_worldstore::discover::WorldEntry::members)
        .filter(|e| e.is_rideable())
        .filter(|e| e.summary.as_ref().is_some_and(|s| &s.name == name))
        .collect();
    // The link's id and version first, then the newest found.
    let entry = candidates
        .iter()
        .find(|e| wanted.is_some_and(|(id, v)| e.id == id && v.is_none_or(|v| e.version == v)))
        .or(candidates.first())
        .copied();
    let mode = course_mode(world, course)?;
    // Not installed: streamed from its manifest (spec 4.7.4 Q4 (a)) – the
    // one the public join found, else the link's `world=` URL.
    if entry.is_none()
        && streaming_on(world)
        && let Some(url) = found_stream.or_else(|| link.world_url().map(str::to_owned))
    {
        info!(manifest = %url, "the server's world is not installed: streaming it");
        return Ok(RideChoice::World { world: url, mode });
    }
    let Some(entry) = entry else {
        let what = link
            .world
            .as_deref()
            .map_or_else(|| name.clone(), |w| format!("{name} ({w})"));
        let how = match link.world_url() {
            Some(url) => format!(
                "fetch it first: ocw-desktop --fetch-world {url} (or install it and use World -> Change world)"
            ),
            None => "install the same world package (World -> Change world lists those found), or ask the host for a link with world=MANIFEST-URL".into(),
        };
        return Err(JoinFailure::WorldMissing(format!(
            "the server rides {what}, which is not installed here: {how}"
        )));
    };
    Ok(RideChoice::World {
        world: entry.spec.clone(),
        mode,
    })
}

/// The server's course as a ride on a world: the route it sent (edges
/// or text), its package route, or a free ride.
fn course_mode(world: &World, course: &ServerCourse) -> Result<WorldMode, JoinFailure> {
    // A route the host sent as an edge list (spec 2.7 Q2 (a): a library
    // route): ridden from a route file of those edges.
    if let Some(edges) = &course.route_edges {
        let args = world.resource::<crate::Args>().clone();
        let file = super::library::keep_sent_route(
            &args,
            edges,
            course.world.as_ref().map(|(n, h)| (n.as_str(), *h)),
        )
        .map_err(JoinFailure::Load)?;
        return Ok(WorldMode::Route(file.to_string_lossy().into_owned()));
    }
    Ok(if course.graph_route.is_empty() {
        WorldMode::FreeRide { start: None }
    } else if !course.graph_route_text.is_empty() {
        // The server's route as it rides it (with its off-road parts, spec
        // 2.2.1): not looked up by name in the package.
        let path = save_joined_route(world, &course.graph_route, &course.graph_route_text)
            .map_err(JoinFailure::Load)?;
        WorldMode::Route(path.display().to_string())
    } else {
        WorldMode::Route(course.graph_route.clone())
    })
}

/// `grid/32n, version V (root 8abbcc2e…)`: a grid version for people.
pub(super) fn grid_label(grid: &ocw_protocol::v1::WorldGridId) -> String {
    let root: String = grid
        .root_sha256
        .iter()
        .take(4)
        .map(|b| format!("{b:02x}"))
        .collect();
    let zone = if grid.zone.is_empty() {
        String::new()
    } else {
        format!("grid/{}, ", grid.zone.to_ascii_lowercase())
    };
    if root.is_empty() {
        format!("{zone}version {} (unsigned)", grid.version)
    } else {
        format!("{zone}version {} (root {root}…)", grid.version)
    }
}

/// Where the server's grid version is on the selected server's files
/// site (`<origin>/worlds/grid/<version>/root.json#<zone>`, spec 4.7.4
/// *The join of a grid world*): what a failure names.
pub(super) fn grid_url_hint(grid: &ocw_protocol::v1::WorldGridId) -> Option<String> {
    let zone = (!grid.zone.is_empty()).then(|| grid.zone.to_ascii_uppercase());
    ocw_client::public::grid_root_url(
        ocw_client::public::selected().join_info(),
        &grid.version,
        zone,
    )
}

/// The ride for a server on a grid world (spec 4.7.4 *The join of a grid
/// world*): the grid loaded here when it is the server's version and root
/// (no catalogue entry needed), else the grid the public join found
/// (`found_stream`, from the join info's `world_grid_version`), the
/// link's `world=` URL, or the server's version on the files site the
/// grid ridden here comes from; else what to ride.
fn grid_choice(
    world: &mut World,
    link: &JoinLink,
    name: &str,
    grid: &ocw_protocol::v1::WorldGridId,
    found_stream: Option<String>,
    mode: WorldMode,
) -> Result<RideChoice, JoinFailure> {
    let spec_here = world.resource::<Args>().world.clone();
    let ours = world
        .get_resource::<crate::connection::ClientState>()
        .and_then(|c| c.0.world_grid().cloned());
    let label = grid_label(grid);
    // The earth (spec 4.7.5 *A join opens the earth at the session's
    // place*): opened where the server opened it, also when this version of
    // it is ridden here from another place.
    if grid.earth {
        let same = ours.is_some_and(|o| o.root_sha256 == grid.root_sha256);
        let spec = [
            (found_stream.as_deref(), true),
            (link.world_url(), true),
            (spec_here.as_deref(), false),
        ]
        .into_iter()
        .filter_map(|(at, servers)| {
            let at = at?;
            let may = streaming_on(world) || !crate::world_stream::is_url(at) || (!servers && same);
            may.then(|| ocw_client::join::earth_spec(at, servers, grid))?
        })
        .next();
        return match spec {
            Some(spec) => {
                info!(world = %spec, "the server rides the earth ({label}): opened at its place");
                Ok(RideChoice::World { world: spec, mode })
            }
            None => Err(JoinFailure::WorldMissing(format!(
                "the server rides {name} on the earth ({label}), and {}",
                if streaming_on(world) {
                    "the link does not say where that map is: join it from Open rooms, or ask its host for a link with world=https://…/earth/root.json"
                } else {
                    "worlds.streaming is off: turn it on (the map is streamed) and join again"
                }
            ))),
        };
    }
    if let (Some(spec), Some(ours)) = (&spec_here, &ours)
        && ours.version == grid.version
        && ours.root_sha256 == grid.root_sha256
    {
        // A grid on a files site by its version's root (a `latest` may
        // have moved on since), else as it was opened.
        let spec = crate::world_stream::session_version_spec(spec, &grid.version)
            .unwrap_or_else(|| spec.clone());
        info!(world = %spec, "the server rides the grid loaded here ({label}): joining with it");
        return Ok(RideChoice::World { world: spec, mode });
    }
    let streaming = streaming_on(world);
    let url = found_stream
        .or_else(|| link.world_url().map(str::to_owned))
        .or_else(|| {
            spec_here
                .as_deref()
                .and_then(|s| crate::world_stream::session_version_spec(s, &grid.version))
        });
    if streaming && let Some(url) = url {
        info!(grid = %url, "the server's grid world ({label}) streams on join");
        return Ok(RideChoice::World { world: url, mode });
    }
    let here = match &ours {
        Some(o) => format!(" (you ride {})", grid_label(o)),
        None => String::new(),
    };
    let how = match grid_url_hint(grid) {
        Some(url) if streaming => format!(
            "ride it from its files site: ocw-desktop --world {url} --join LINK (or --join public)"
        ),
        Some(url) => format!(
            "turn worlds.streaming on (a grid world is streamed) and ride it: ocw-desktop --world {url} --join LINK"
        ),
        None => "ride the server's grid version from its files site (ocw-desktop --world https://…/worlds/grid/VERSION/root.json)".into(),
    };
    Err(JoinFailure::WorldMissing(format!(
        "the server rides the grid world {name} ({label}), which is not loaded here{here}: {how}"
    )))
}

/// Saves a route a server sent (`Welcome.graph_route_text` /
/// `route_file_text`) as `<Routes>/joined/NAME.ocw-graph-route` (or
/// `.ocwroute` for a route file) – the ride loads it from there; the next
/// join of the same route replaces it.
fn save_joined_route(world: &World, name: &str, text: &str) -> Result<std::path::PathBuf, String> {
    let dir = super::user_routes_dir(world)
        .ok_or("no data directory to keep the server's route in")?
        .join("joined");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(joined_route_file_name(name, text));
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// The file name a joined route is kept under.
fn joined_route_file_name(name: &str, text: &str) -> String {
    let stem: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    let stem = if stem.is_empty() {
        "route".to_owned()
    } else {
        stem
    };
    let ext = if text.starts_with("ocw-route") {
        "ocwroute"
    } else {
        "ocw-graph-route"
    };
    format!("{stem}.{ext}")
}

/// The trust dialog first for a world signed by an unknown user key
/// (spec §4.7 *User keys*), then the load.
fn consent_then_load(world: &mut World, choice: RideChoice) -> Result<(), String> {
    if let RideChoice::World { world: spec, .. } = &choice {
        let opts = crate::worlds::load_options(world.resource::<Args>())?;
        match ocw_worldstore::consent_needed(spec, &opts) {
            Ok(Some(request)) => {
                world.resource_mut::<Probe>().waiting = Some(choice);
                let msg = ocw_ui::trust::ask(
                    world,
                    request,
                    Some("join.continue".into()),
                    Some("join.cancel".into()),
                    true,
                );
                world.resource_mut::<ConsoleState>().print(msg);
                return Ok(());
            }
            Ok(None) | Err(ocw_worldstore::LoadError::NotFound(..)) => {}
            Err(e) => return Err(format!("REFUSED: {e}")),
        }
    }
    load(world, choice).map(|_| ())
}

fn load(world: &mut World, choice: RideChoice) -> Result<String, String> {
    let course = world
        .get_resource::<Probe>()
        .and_then(|p| p.course.clone())
        .ok_or("no join in progress")?;
    let name = course
        .world
        .as_ref()
        .map_or_else(|| course.route_id.clone(), |(n, _)| n.clone());
    // A grid world: the root loaded must be the server's (its SHA-256 is
    // the world's content hash, spec 4.7.4 S-3c).
    let (name, sha256, hint) = match &course.grid {
        Some(g) if g.earth => (
            format!("{name} ({})", grid_label(g)),
            g.root_sha256.clone(),
            Some("join again from Open rooms".to_owned()),
        ),
        Some(g) if !g.root_sha256.is_empty() => (
            format!("{name} ({})", grid_label(g)),
            g.root_sha256.clone(),
            Some(match grid_url_hint(g) {
                Some(url) => {
                    format!("ride the server's version: ocw-desktop --world {url} --join LINK")
                }
                None => "ride the server's grid version".to_owned(),
            }),
        ),
        _ => (name, Vec::new(), None),
    };
    let follow = Follow {
        name,
        sha256,
        graph_hash: course.world.as_ref().map(|(_, h)| *h),
        then: Then::Join,
        hint,
    };
    super::start_load(world, choice, Some(follow))
}

/// The course is loaded: the probe becomes the next session's link and
/// the options say where the ride is (`--server`).
pub(super) fn take_link(world: &mut World, args: &mut Args) -> Result<(), String> {
    let p = world
        .remove_resource::<Probe>()
        .ok_or("the join was cancelled")?;
    let client = p
        .client
        .into_inner()
        .map_err(|_| "the join link broke".to_string())?;
    if let LinkStatus::Closed(reason) = client.status() {
        let why = JoinFailure::from_closed(&reason);
        world.resource_mut::<JoinUi>().info.flow.fail(why.clone());
        return Err(format!("not joined: {}", why.message()));
    }
    args.server = Some(p.link.server_spec());
    args.server_cert = p.link.cert.clone();
    args.insecure_dev = p.link.cert.is_none();
    crate::reconnect::joined_link(world, &p.link);
    world.resource_mut::<PendingLink>().0 = Some(std::sync::Mutex::new((
        ServerLink::Remote(Box::new(client)),
        p.replay.messages,
    )));
    Ok(())
}

/// The ride alone the rider chose ([`super::Then::Alone`]) has loaded and
/// starts: no join goes on, the page is as after `leave`.
pub(super) fn left(world: &mut World) {
    if world.resource::<JoinUi>().info.flow.busy() {
        cancel(world);
    }
    world.resource_mut::<JoinUi>().info.flow.leave();
}

/// The join waits for the trust dialog's answer.
pub(super) fn waits_for_trust(world: &World) -> bool {
    world
        .get_resource::<Probe>()
        .is_some_and(|p| p.waiting.is_some())
}

/// Riding on the server now.
pub(super) fn switched(world: &mut World) {
    world.resource_mut::<ConsoleState>().permission = Permission::User;
    let mut ui = world.resource_mut::<JoinUi>();
    ui.info.flow.switched();
    let (link, course) = match &ui.info.flow.state {
        JoinState::Joined { link, course } => (link.clone(), course.describe()),
        _ => return,
    };
    ui.remember(&link, &course);
    let msg = format!("game server: joined {}: {course}", link.server_spec());
    info!("{msg}");
    world.resource_mut::<ConsoleState>().print(msg);
}

pub(super) fn load_failed(world: &mut World, e: &str) {
    let why = if e.contains("differs from the server") {
        JoinFailure::WorldMismatch(e.to_owned())
    } else {
        JoinFailure::Load(e.to_owned())
    };
    fail(world, why);
}

/// `--join LINK`: the line to run at the start.
pub fn startup_line(link: &str) -> String {
    format!("join \"{}\"", link.replace('"', ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_startup_line_quotes_the_link() {
        assert_eq!(
            startup_line("ocw://h?cert=ab&route=Lake Loop"),
            "join \"ocw://h?cert=ab&route=Lake Loop\""
        );
    }
}
