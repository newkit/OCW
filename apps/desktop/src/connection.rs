//! Bevy glue between the server link and [`ClientCore`]: the in-process
//! local server (default), or a remote server over QUIC (`--server`, spec
//! §6.2). Devices (trainers, sensors) are handled in `devices.rs`.

use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use clap::{Arg, Command, value_parser};
use ocw_protocol::v1::{self, client_message::Msg as C};
use ocw_protocol::{client_message, encode};
use ocw_render::RideView;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_server::Course;
use ocw_server::local::{LocalConnection, LocalServer, SteppedServer};
use ocw_server::net::{ClientOptions, LinkStatus, NetClient, ServerTrust};
use ocw_sim::FreeRideStart;
use ocw_ui::room::{NOT_RIDING, in_ride};
use ocw_world::{RoadNetwork, Route, RoutePlan};

use crate::Args;
use crate::client::{ClientCore, Notice};
use crate::event::GhostOutcome;
use crate::ghost::GhostStore;

pub struct ConnectionPlugin {
    pub route: Route,
}

/// Free ride on the road graph (`--free-ride`): inserted by the app before
/// [`ConnectionPlugin`]; without it the session rides the route.
#[derive(Resource, Clone)]
pub struct FreeRideSetup {
    pub net: Arc<RoadNetwork>,
    pub start: FreeRideStart,
    /// The projection of the package's local metres (spec 4.7.3 KP).
    pub projection: ocw_world::geo::Projection,
    /// A route on the road graph to follow (`--route NAME`, `--route-gpx`).
    pub plan: Option<Arc<RoutePlan>>,
}

impl Plugin for ConnectionPlugin {
    fn build(&self, app: &mut App) {
        // In the start room no ride runs yet (spec 3.2.8): the session
        // starts with the ride.
        if !ocw_ui::room::in_room(app.world()) {
            start_session(app.world_mut(), self.route.clone());
        }
        if !app.world().contains_resource::<Ghosts>() {
            app.insert_resource(Ghosts(crate::ghost::default_dir().map(GhostStore::new)));
        }
        // How the shared UI plugins (`ocw_ui`: menu, weather, time, events,
        // collisions) reach the client and the server (spec §14 Phase 10, B6).
        app.insert_resource(ocw_ui::RideAccess {
            client: |w| w.get_resource::<ClientState>().map(|c| &c.0),
            client_mut: |w| {
                w.get_resource_mut::<ClientState>()
                    .map(|c| c.map_unchanged(|c| &mut c.0))
            },
            send: |w, bytes| {
                if let Some(link) = w.get_resource::<Link>() {
                    link.send_bytes(bytes);
                }
            },
        });
        app.init_resource::<LinkNotice>()
            .init_resource::<WorldChangeInbox>()
            .init_resource::<PendingLink>()
            .init_resource::<HostStart>()
            .init_resource::<Replay>()
            // The rejoin after a lost connection (spec 6.2 *Rejoin*).
            .add_systems(
                PreUpdate,
                (poll_server, link_status, crate::reconnect::drive)
                    .chain()
                    .after(ocw_ui::net::CatchUpSet)
                    .run_if(in_ride),
            )
            .add_systems(Update, dev_from_server)
            .add_systems(
                PreUpdate,
                clock_catch_up
                    .before(ocw_ui::net::CatchUpSet)
                    .run_if(in_ride),
            )
            .add_systems(FixedUpdate, (step_server, predict).chain().run_if(in_ride))
            .add_systems(
                Update,
                (
                    send_steer,
                    ghost_io,
                    update_view.in_set(ocw_ui::RideViewSet),
                )
                    .run_if(in_ride),
            );
        if !app.is_plugin_added::<ocw_ui::collisions::CollisionsPlugin>() {
            app.add_plugins((
                ocw_ui::collisions::CollisionsPlugin,
                // `ride.roundabout_exit` (spec 2.2.1).
                ocw_ui::roundabout::RoundaboutPlugin,
                ocw_ui::events::EventsPlugin,
                // The rider status signs (spec §2.6).
                ocw_ui::status::StatusPlugin,
                // `traffic` and the `[traffic]` settings (spec 14 Phase 18).
                ocw_ui::traffic::TrafficPlugin,
                // `hr.test`: a test heart rate for the HUD's heart.
                ocw_ui::hr_test::HrTestPlugin,
            ));
        }
        // A steering plate's settings, calibration and `steer.*` (spec
        // 3.4.3; shared with the browser).
        if !app.is_plugin_added::<ocw_ui::steering::SteeringPlugin>() {
            app.add_plugins(ocw_ui::steering::SteeringPlugin);
        }
        // `--steering-log`: the steering debug log on for this run.
        if app
            .world()
            .get_resource::<Args>()
            .is_some_and(|a| a.steering_log)
        {
            app.world_mut()
                .resource_mut::<ocw_ui::steering_log::SteeringLog>()
                .session = Some(true);
        }
        // The network overlay's numbers and the catch-up after a long
        // frame (spec 6.2.1 N12; shared with the browser).
        if !app.is_plugin_added::<ocw_ui::net::NetPlugin>() {
            app.add_plugins(ocw_ui::net::NetPlugin);
        }
        // The frame-time recorder, `perf`, the performance graph (spec
        // 11.4.2 S5; shared with the browser).
        if !app.is_plugin_added::<ocw_ui::perf::PerfPlugin>() {
            app.add_plugins(ocw_ui::perf::PerfPlugin);
        }
        crate::reconnect::build(app);
        // `net check [HOST]`: a server check without joining.
        crate::netcheck::console::build(app);
        register_commands(app);
    }
}

/// When the current ride session started (game time, s): the HUD's ride
/// time counts from it (an in-app ride switch starts a new session).
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct SessionStart(pub f64);

/// Starts a ride session: the server (local thread, stepped or remote)
/// for `route` or the [`FreeRideSetup`] in `world`, and a new
/// [`ClientCore`] that joins it. Inserts [`Link`] and [`ClientState`],
/// replacing the old session's (dropping the old local server's link ends
/// its thread). Used at the start and by the ride switch (`ride` module).
pub fn start_session(world: &mut World, route: Route) {
    start_session_with(world, route, false);
}

/// The link the next session rides on, made by Ride → Join (the probe
/// connection, with what it received so far) or by Ride → Host a ride
/// (the hosted local server); [`start_session_with`] takes it first.
#[derive(Resource, Default)]
pub struct PendingLink(pub Option<Mutex<(ServerLink, Vec<Vec<u8>>)>>);

/// Ride → Host a ride: the next session's server takes riders over the
/// network (`LocalServer::spawn_hosting`).
pub struct HostNext {
    /// The bound QUIC endpoint (bound before the course was loaded, so a
    /// port in use is reported at once).
    pub net: ocw_server::net::NetServer,
    pub bots: u32,
    /// Everyone may change the time and weather (else the host only).
    pub open: bool,
    /// The bundled voice server's configuration (spec §7.1.6 V2), when it
    /// runs: the hosted server grants voice tokens with its keys.
    pub voice: Option<ocw_server::voice::VoiceConfig>,
}

/// The host start waiting for the session (taken by [`start_session_with`]).
#[derive(Resource, Default)]
pub struct HostStart(pub Option<Mutex<HostNext>>);

/// The hosted server's counts (riders, network peers), while hosting.
#[derive(Resource, Clone)]
pub struct HostCounts(pub Arc<ocw_server::local::HostCounts>);

/// Messages received before the session's client existed (the join's
/// probe): handed to the new client first.
#[derive(Resource, Default)]
pub struct Replay(pub Vec<Vec<u8>>);

/// The rider's hello as the next session would send it (profile, look,
/// parts, damage, sign-in), without a course: Ride → Join's probe
/// (`ocw_client::join::probe_hello` takes the world out).
pub fn rider_hello(world: &mut World) -> Vec<u8> {
    let args = world.resource::<Args>().clone();
    let rider = crate::settings::local_rider(world);
    let profile = rider.physics();
    let parts = crate::workshop::riding_parts(world, &rider.name, profile.bike);
    let damage = crate::workshop::riding_damage(world, &rider.name);
    let look = crate::workshop::riding_look(world, &rider.name, profile.bike, rider.look());
    let mut client = ClientCore::new(Route::test_loop(), args.name.clone(), profile)
        .with_look(look)
        .with_parts(&parts)
        .with_damage(damage);
    client.set_access_token(crate::account::access_token(world));
    client.set_roundabout_exit(ocw_ui::roundabout::exit_at_start(world));
    // The course still has to load: not off without the rider.
    client.wait_at_start();
    ocw_client::join::probe_hello(&client.hello())
}

/// A server's world change (spec §3.2.1), until the ride module loads it.
#[derive(Resource, Default)]
pub struct WorldChangeInbox(pub Option<v1::WorldChange>);

/// [`start_session`]; with `keep_link` a remote server's connection stays
/// and the new client joins on it (after the host switched the world: the
/// server restarted its session, the connection order – the host – stays).
pub fn start_session_with(world: &mut World, route: Route, keep_link: bool) {
    // Out of the start room (spec 3.2.8), if the rider is in it.
    let from_room = ocw_ui::room::enter_ride(world);
    if from_room {
        // The ride's folder is named after its own start.
        world.remove_resource::<crate::activities::SessionFolder>();
    }
    let args = world.resource::<Args>().clone();
    let free = world.get_resource::<FreeRideSetup>().cloned();
    // Where the session is on the globe (the server fetches real weather
    // there; spec §14 Phase 9, S7): the package's origin, else the route's.
    let geo = free
        .as_ref()
        .map(|f| f.projection)
        .or(route.geo_projection());
    // The rider profile's weight and bike (physics profile id) go to
    // the server in the hello and into the prediction (spec §2.5,
    // §3.2.1); the look is cosmetic, for the other clients.
    let rider = crate::settings::local_rider(world);
    let profile = rider.physics();
    let autodrive = crate::settings::autodrive_at_start(world);
    let (course, client) = match free {
        Some(FreeRideSetup {
            net,
            projection,
            plan: Some(plan),
            ..
        }) => (
            Course::RouteRide {
                net: net.clone(),
                plan: plan.clone(),
            },
            ClientCore::free_ride(net, args.name.clone(), profile)
                .with_projection(projection)
                .with_route_plan(plan),
        ),
        Some(f) => (
            Course::FreeRide {
                net: f.net.clone(),
                start: f.start,
            },
            ClientCore::free_ride(f.net, args.name.clone(), profile).with_projection(f.projection),
        ),
        None => (
            Course::Route(route.clone()),
            ClientCore::new(route, args.name.clone(), profile),
        ),
    };
    // A world across a UTM zone seam (spec 4.7.5 W1, E3): the GPS line,
    // the FIT track and the sun's place by the zone each point lies in.
    let client = match world.get_resource::<ocw_render::package::PackageWorld>() {
        Some(pw) => client.with_zone_frames(ocw_world::ride_frame::ZoneFrames::of(&pw.set)),
        None => client,
    };
    let mut client = client;
    if ocw_ui::start_cover::holds_ride(world) {
        client.wait_at_start();
    }
    let rules = world
        .get_resource::<crate::collisions::CollisionSettings>()
        .copied()
        .unwrap_or_default();
    // The bike's parts (spec §14 Phase 4, 4G): ids only, the server has
    // the catalogue.
    let parts = crate::workshop::riding_parts(world, &rider.name, profile.bike);
    // The condition from earlier rides (spec §14 Phase 12 Q6): the
    // garage's, healed over the real time since.
    let damage = crate::workshop::riding_damage(world, &rider.name);
    let look = crate::workshop::riding_look(world, &rider.name, profile.bike, rider.look());
    let mut client = client
        .with_autodrive_at_start(autodrive)
        .with_look(look)
        .with_parts(&parts)
        .with_damage(damage);
    client.set_proximity_cue(rules.proximity_cue);
    // The grid world's version this client rides (spec 4.7.4 S-3c).
    client.set_world_grid(
        world
            .get_resource::<crate::worlds::WorldInfo>()
            .and_then(|i| i.grid.clone()),
    );
    client.set_hit_warning(rules.hit_warning);
    client.set_roundabout_exit(ocw_ui::roundabout::exit_at_start(world));
    let start_m = match &course {
        Course::Route(route) => crate::start_point(&args, route),
        Course::FreeRide { .. } | Course::RouteRide { .. } => 0.0,
    };
    let bot_power = crate::settings::bot_power_at_start(world);
    // A link made by Join / Host (see [`PendingLink`]).
    let pending = world
        .get_resource_mut::<PendingLink>()
        .and_then(|mut p| p.0.take())
        .and_then(|m| m.into_inner().ok());
    // The old session's link goes first: its local server thread ends.
    let old = world.remove_resource::<Link>();
    let kept = match old {
        Some(link) if keep_link && args.server.is_some() => {
            match link.server.into_inner().expect("not poisoned") {
                remote @ ServerLink::Remote(_) => Some(remote),
                _ => None,
            }
        }
        _ => None,
    };
    let joined = pending.is_some();
    let host = world
        .get_resource_mut::<HostStart>()
        .and_then(|mut h| h.0.take())
        .and_then(|m| m.into_inner().ok());
    world.remove_resource::<HostCounts>();
    let mut server = if let Some((link, replay)) = pending {
        world.insert_resource(Replay(replay));
        link
    } else if let Some(h) = host {
        // Hosting (spec §3.2.1 *Host a ride*): the shared server's rules,
        // the host decides (the conditions for everyone if asked).
        let conditions = if h.open {
            ocw_server::ClockAccess::Anyone
        } else {
            ocw_server::ClockAccess::Host
        };
        let config = ocw_server::ServerConfig {
            bots: h.bots,
            allow_dev_commands: false,
            starts_when_seen: false,
            clock_access: conditions,
            weather_access: conditions,
            world_access: ocw_server::ClockAccess::Host,
            god_access: ocw_server::ClockAccess::Host,
            collision_access: ocw_server::ClockAccess::Host,
            // The bundled voice server of this hosting (§7.1.6 V2).
            voice: h.voice,
            // Hosting a ride on a library route (spec 2.7 Q2 (a)): the
            // riders who join get its edge list with the Welcome.
            sent_route: crate::ride::library::hosted_route(&args, &course),
            // A route file of the host's – one imported from a GPX (spec
            // 2.7 *GPX routes for hosted rides*, G1 (b)): the riders who
            // join get its full text, off-road steps included.
            shared_route_text: args
                .route
                .as_deref()
                .and_then(ocw_server::shared_route_file_text),
            // A streamed grid world (spec 4.7.4): every Welcome names its
            // version, so the riders who join stream the same one.
            world_grid: world
                .get_resource::<crate::worlds::WorldInfo>()
                .and_then(|i| i.grid.clone()),
            ..local_config_at(&args, start_m, geo, bot_power)
        };
        let (conn, counts) = LocalServer::spawn_hosting(course, config, h.net)
            .expect("failed to start the hosted server thread");
        world.insert_resource(HostCounts(counts));
        ServerLink::Threaded(conn)
    } else if let Some(link) = kept {
        link
    } else if let Some(spec) = &args.server {
        ServerLink::Remote(Box::new(connect_remote(&args, spec)))
    } else if args.capture.is_some() {
        // Frame capture: the server shares the client's fixed-step game time.
        ServerLink::Stepped(Box::new(SteppedServer::with_config(
            course,
            local_config_at(&args, start_m, geo, bot_power),
        )))
    } else {
        ServerLink::Threaded(
            LocalServer::spawn_with(course, local_config_at(&args, start_m, geo, bot_power))
                .expect("failed to start local server thread"),
        )
    };
    // Signed in (spec §9.1): a shared ride gets the access token in the
    // hello; the local servers have no sign-in (the rider is who they are).
    if matches!(server, ServerLink::Remote(_)) {
        client.set_access_token(crate::account::access_token(world));
        // Voice choices by name are remembered per server (§7.1.7 Q9).
        client.set_server_scope(args.server.as_deref().unwrap_or_default());
        // A hosted ride's room of that server (spec 6.2 *Rooms*).
        client.set_room(crate::reconnect::room(world));
    }
    // A joined server has the hello of the probe (a second one is
    // ignored); a hosted one gets it now.
    if !(joined && matches!(server, ServerLink::Remote(_))) {
        server.send(client.hello());
    }
    // Real weather at the start of the ride (spec §14 Phase 9, 9A "default
    // = real", S7): on the local servers, by the setting `weather.real`,
    // not in screenshot / capture runs unless --real-weather true, never
    // in unit tests (no network).
    if !matches!(server, ServerLink::Remote(_)) && crate::weather::real_at_start(world, &args) {
        server.send(crate::weather::real_message(world));
    }
    // The rider's collision rules (spec §14 Phase 12A), if not the defaults.
    if let Some(m) = rules.rules_message() {
        server.send(m);
    }
    // … and damage (12E, Q1: off unless the rider switched it on).
    if let Some(m) = rules.damage_message() {
        server.send(m);
    }
    // Road traffic (spec 14 Phase 18, Q1 / Q2): the local and hosted
    // servers follow the rider's `traffic.road` / `traffic.manners`; a
    // joined ride's is its host's.
    if !matches!(server, ServerLink::Remote(_))
        && let Some(m) = world
            .get_resource::<ocw_ui::traffic::TrafficSettings>()
            .and_then(|t| t.session_message())
    {
        server.send(m);
    }
    // Weather physics (spec §14 Phase 9, S6): local rides follow the
    // setting `weather.physics` (on by default); a shared ride is the host's.
    if !matches!(server, ServerLink::Remote(_))
        && let Some(m) = crate::weather::physics_message(world)
    {
        server.send(m);
    }
    let now = world
        .get_resource::<Time>()
        .map_or(0.0, |t| t.elapsed_secs_f64());
    let remote = matches!(server, ServerLink::Remote(_));
    world.insert_resource(Link {
        server: Mutex::new(server),
    });
    // A simulated network between the local server and this app (tests,
    // spec 6.2.1 `--net-sim`).
    match args.net_sim.as_deref().map(|n| net_sim(n, &args, now)) {
        Some(Ok(sim)) if !remote => {
            info!(profile = %sim.profile().name, "simulated network on the server's messages");
            world.insert_resource(NetSim(Mutex::new(sim)));
        }
        Some(Err(e)) => {
            error!("--net-sim: {e}");
            world.remove_resource::<NetSim>();
        }
        _ => {
            world.remove_resource::<NetSim>();
        }
    }
    // No rejoin from the old session; a remote one keeps the link it
    // joined by (spec 6.2 *Rejoin*).
    crate::reconnect::on_new_session(world, remote);
    if from_room
        && let Some(mut s) = world.get_resource_mut::<crate::strava::recording::StravaRec>()
    {
        // Set up without a route in the room.
        s.0.set_route(client.course_name());
    }
    world.insert_resource(ClientState(client));
    world.insert_resource(SessionStart(now));
}

/// Runs `f` on this session's stepped local server (frame capture; tests
/// replace its weather fetcher with recorded answers).
#[cfg(test)]
pub fn with_stepped_server<R>(world: &World, f: impl FnOnce(&mut SteppedServer) -> R) -> Option<R> {
    let link = world.get_resource::<Link>()?;
    let mut s = link.server.lock().ok()?;
    match &mut *s {
        ServerLink::Stepped(st) => Some(f(st)),
        _ => None,
    }
}

/// The local servers' configuration with the place on the globe. A number
/// in `OCW_AIR_SEED` gives every run the same simulated aircraft (pictures
/// to compare, scripts/air-lights-scenes.toml); else each session has its own.
fn local_config_at(
    args: &Args,
    start_m: f64,
    geo: Option<ocw_world::geo::Projection>,
    bot_power: ocw_server::botpower::BotPower,
) -> ocw_server::ServerConfig {
    ocw_server::ServerConfig {
        bot_power,
        geo_origin: geo.map(|p| p.origin()),
        geo_projection: geo,
        air_seed: std::env::var("OCW_AIR_SEED")
            .ok()
            .and_then(|v| v.trim().parse().ok()),
        ..ocw_server::local::local_config(args.bots, start_m)
    }
}

/// Connects to a remote server (`--server ADDR`). Bad options end the
/// program with a message; a server that cannot be reached is shown in the
/// HUD instead (the link closes).
fn connect_remote(args: &Args, spec: &str) -> NetClient {
    let fail = |e: String| -> ! {
        eprintln!("--server {spec}: {e}");
        std::process::exit(2);
    };
    let (addr, name) = ocw_server::net::resolve(spec).unwrap_or_else(|e| fail(e));
    let trust = ServerTrust::for_server(addr, args.server_cert.as_deref(), args.insecure_dev)
        .unwrap_or_else(|e| fail(e));
    info!(%addr, "game server: connecting (UDP/QUIC)");
    NetClient::connect(addr, &name, &trust, ClientOptions::default()).unwrap_or_else(|e| fail(e))
}

/// The server: the local one on its own real-time thread, stepped by the
/// app (frame capture with a fixed time step per frame), or remote.
pub enum ServerLink {
    Threaded(LocalConnection),
    Stepped(Box<SteppedServer>),
    Remote(Box<NetClient>),
}

impl ServerLink {
    fn send(&mut self, bytes: Vec<u8>) {
        match self {
            // A send error means the server thread ended; nothing to do then.
            Self::Threaded(c) => {
                let _ = c.to_server.send(bytes);
            }
            Self::Stepped(s) => s.send(&bytes),
            Self::Remote(c) => c.send(bytes),
        }
    }

    fn receive(&mut self) -> Vec<Vec<u8>> {
        match self {
            Self::Threaded(c) => c.from_server.try_iter().collect(),
            Self::Stepped(s) => s.drain(),
            Self::Remote(c) => c.receive(),
        }
    }

    /// A line for the HUD while the remote link is not up (none otherwise).
    fn hud_line(&self) -> Option<String> {
        match self {
            Self::Remote(c) => match c.status() {
                LinkStatus::Connecting => Some("Connecting to the server …".into()),
                LinkStatus::Connected { .. } => None,
                LinkStatus::Closed(reason) => Some(format!("Disconnected: {reason}")),
            },
            _ => None,
        }
    }
}

/// The simulated network on the server's messages (`--net-sim`, spec
/// 6.2.1): snapshots as datagrams, the rest on the stream.
#[derive(Resource)]
pub struct NetSim(Mutex<ocw_server::netsim::Link>);

/// The `--net-sim` link: a named profile, the outage from
/// `--net-sim-outage` (after the session's start at `start_s`).
fn net_sim(name: &str, args: &Args, start_s: f64) -> Result<ocw_server::netsim::Link, String> {
    let mut p = ocw_server::netsim::Profile::named(name)
        .ok_or_else(|| format!("unknown network profile {name:?}"))?;
    if let Some(o) = &args.net_sim_outage {
        let (a, b) = o
            .split_once(':')
            .ok_or_else(|| format!("outage {o:?}: START:SECONDS"))?;
        let parse = |x: &str| {
            x.trim()
                .parse::<f64>()
                .map_err(|e| format!("outage {o:?}: {e}"))
        };
        p.outages.push((start_s + parse(a)?, parse(b)?));
    }
    Ok(ocw_server::netsim::Link::new(p, args.net_sim_seed))
}

/// Link to the server (receivers are not `Sync`, hence the mutex).
#[derive(Resource)]
pub struct Link {
    pub(crate) server: Mutex<ServerLink>,
}

impl Link {
    /// A network link to a remote game server.
    fn is_remote(&self) -> bool {
        matches!(
            *self.server.lock().expect("not poisoned"),
            ServerLink::Remote(_)
        )
    }
}

/// The remote link's HUD line ([`ServerLink::hud_line`]), updated every frame.
#[derive(Resource, Default)]
pub struct LinkNotice(pub Option<String>);

impl Link {
    pub fn send_bytes(&self, bytes: Vec<u8>) {
        self.server.lock().expect("not poisoned").send(bytes);
    }

    pub fn send(&self, msg: C) {
        self.send_bytes(encode(&client_message(msg)));
    }
}

#[derive(Resource)]
pub struct ClientState(pub ClientCore);

/// The ride's client for a console command; an answer without a ride (the
/// start room, spec 3.2.8).
fn ride(world: &World) -> Result<&ClientCore, String> {
    match world.get_resource::<ClientState>() {
        Some(c) => Ok(&c.0),
        None => Err(NOT_RIDING.into()),
    }
}

/// [`ride`], mutable.
fn ride_mut(world: &mut World) -> Result<Mut<'_, ClientState>, String> {
    world
        .get_resource_mut::<ClientState>()
        .ok_or_else(|| NOT_RIDING.into())
}

/// The ride's link to its server, for a console command.
fn ride_link(world: &World) -> Result<&Link, String> {
    world
        .get_resource::<Link>()
        .ok_or_else(|| NOT_RIDING.into())
}

/// A remote server that accepts dev commands (`ocw-server --dev-commands`,
/// for tests; its welcome says so) allows the dev console commands, as the
/// local server does.
fn dev_from_server(
    client: Option<Res<ClientState>>,
    link: Option<Res<Link>>,
    console: Option<ResMut<ConsoleState>>,
) {
    let Some(mut console) = console else {
        return;
    };
    if link.is_some_and(|l| l.is_remote())
        && client.is_some_and(|c| c.0.dev_commands_allowed())
        && console.permission < Permission::Dev
    {
        console.permission = Permission::Dev;
    }
}

/// Where time-trial ghosts are kept (`None`: nowhere, e.g. in tests).
#[derive(Resource)]
pub struct Ghosts(pub Option<GhostStore>);

/// Loads the ghost a time trial needs and keeps a finished effort if it
/// is the best (spec §2.3).
fn ghost_io(
    ghosts: Res<Ghosts>,
    mut client: ResMut<ClientState>,
    mut console: ResMut<ConsoleState>,
) {
    if let Some(key) = client.0.wants_ghost() {
        let ghost = ghosts.0.as_ref().and_then(|g| g.load(&key));
        match &ghost {
            Some(g) => {
                info!(course = %key.course, length_m = key.length_m, best_s = g.duration_s(), "ghost loaded")
            }
            None => info!(course = %key.course, length_m = key.length_m, "no ghost yet"),
        }
        client.0.set_ghost(key, ghost);
    }
    if let Some((key, trace)) = client.0.take_finished_trace() {
        let outcome = match &ghosts.0 {
            Some(store) => store.save_if_better(&key, &trace),
            None => GhostOutcome::Failed,
        };
        let line = crate::event::outcome_line(outcome, trace.duration_s());
        info!(course = %key.course, length_m = key.length_m, time_s = trace.duration_s(), ?outcome, "time trial finished");
        console.print(format!(
            "time trial: {} - {line}",
            crate::event::race_time(trace.duration_s())
        ));
        client.0.set_ghost_outcome(outcome);
    }
}

/// Ticks the stepped server (frame capture) at the fixed physics rate.
fn step_server(link: Res<Link>) {
    if let ServerLink::Stepped(s) = &mut *link.server.lock().expect("not poisoned") {
        s.tick();
    }
}

/// Where [`poll_server`] puts what the ride glue handles later: a world
/// change, the messages a join received first, a restart by the server;
/// a refused world is said on the screen.
type Inboxes<'w, 's> = (
    Option<ResMut<'w, WorldChangeInbox>>,
    Option<ResMut<'w, Replay>>,
    Option<ResMut<'w, crate::ride::SharedRestart>>,
    Commands<'w, 's>,
);

/// Handles server messages: welcome, snapshots, command results.
///
/// Times are game time (Bevy's virtual clock): equal to wall-clock time in
/// normal runs, a fixed step per frame during frame capture.
#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
fn poll_server(
    link: Res<Link>,
    time: Res<Time>,
    mut client: ResMut<ClientState>,
    mut console: ResMut<ConsoleState>,
    voice: Option<ResMut<crate::voice::PendingVoiceGrants>>,
    (inbox, replay, restarted, mut commands): Inboxes,
    mut events: Option<ResMut<crate::reconnect::LinkEvents>>,
    net_sim: Option<Res<NetSim>>,
) {
    let mut restarted = restarted;
    let mut voice = voice;
    let mut inbox = inbox;
    let mut messages = replay
        .map(|mut r| std::mem::take(&mut r.0))
        .unwrap_or_default();
    let now = time.elapsed_secs_f64();
    let fresh = link.server.lock().expect("not poisoned").receive();
    match &net_sim {
        Some(sim) => {
            let mut sim = sim.0.lock().expect("not poisoned");
            for m in fresh {
                let ch = if ocw_server::wire::server_unreliable(&m) {
                    ocw_server::netsim::Channel::Datagram
                } else {
                    ocw_server::netsim::Channel::Stream
                };
                sim.send(now, ch, m);
            }
            messages.extend(sim.receive(now).into_iter().map(|(_, m)| m));
        }
        None => messages.extend(fresh),
    }
    for bytes in messages {
        match client.0.on_server_message(&bytes, now) {
            Some(Notice::Joined { rider_id, route_id }) => {
                info!(rider = %rider_id, route = %route_id, resumed = client.0.resumed(), "joined session");
                if let Some(e) = events.as_mut() {
                    e.joined = true;
                }
                // The server replaced the name (spec §14 Phase 4, 4N N1).
                if let Some(note) = client.0.name_note() {
                    console.print(note.to_string());
                }
                // Another physics model on the server (spec 5.1).
                if let Some(note) = client.0.physics_note() {
                    warn!("{note}");
                    console.print(note);
                }
                // Another version of the session's grid world (spec 4.7.4 S-3c).
                if let Some(note) = client.0.world_version_note() {
                    console.print(note);
                }
            }
            Some(Notice::Rejected(reason)) => {
                error!(%reason, "server rejected us");
                console.print(format!("game server: refused: {reason}"));
                if let Some(e) = events.as_mut() {
                    e.rejected = Some(reason);
                }
            }
            Some(Notice::CommandResult(text)) => console.print(text),
            // The menu it was asked from has closed: on the screen, too.
            Some(Notice::WorldRefused(why)) => {
                warn!("the server did not switch the world: {why}");
                console.print(format!("error: {why}"));
                commands.queue(move |w: &mut World| ocw_ui::world_list::say_refused(w, &why));
            }
            Some(Notice::God { event, message }) => {
                info!(?event, "{message}");
                console.print(message);
            }
            Some(Notice::Voice(grant)) => {
                if let Some(v) = voice.as_mut() {
                    v.0.push(grant);
                }
            }
            Some(Notice::Restarted) => {
                info!("the server restarted the ride at its start");
                if let Some(r) = restarted.as_mut() {
                    r.0 = true;
                }
            }
            Some(Notice::WorldChange(change)) => {
                info!(world = %change.package_id, version = change.version, by = %change.by, "the server switched the world");
                console.print(format!(
                    "{} switched the world to {} ({} v{})",
                    if change.by.is_empty() {
                        "the host"
                    } else {
                        change.by.as_str()
                    },
                    change.name,
                    change.package_id,
                    change.version
                ));
                if let Some(i) = inbox.as_mut() {
                    i.0 = Some(*change);
                }
            }
            None => {}
        }
    }
}

/// Remote link: the HUD line and the snapshot age for the prediction
/// (half the round trip). A drop is the rejoin's (`crate::reconnect`): it
/// says so on the console and replaces the line while it rejoins.
fn link_status(link: Res<Link>, mut client: ResMut<ClientState>, mut notice: ResMut<LinkNotice>) {
    let server = link.server.lock().expect("not poisoned");
    let ServerLink::Remote(c) = &*server else {
        return;
    };
    if let Some(rtt) = c.rtt() {
        client.0.set_snapshot_age(rtt.as_secs_f64() / 2.0);
    }
    let line = server.hud_line();
    if line != notice.0 {
        notice.0 = line;
    }
}

/// A long frame's dropped time is caught up by the prediction while the
/// server runs on its own clock (remote, the local server's thread), never
/// with the stepped server of frame capture (spec 6.2.1 N12).
fn clock_catch_up(link: Res<Link>, mut catch_up: ResMut<ocw_ui::net::ClockCatchUp>) {
    let own_clock = !matches!(
        &*link.server.lock().expect("not poisoned"),
        ServerLink::Stepped(_)
    );
    if catch_up.0 != own_clock {
        catch_up.0 = own_clock;
    }
}

/// Client-side prediction of the local rider, at the fixed physics rate.
fn predict(mut client: ResMut<ClientState>) {
    client.0.predict_step();
}

/// Sends the steering intent when the target changed, the exit choice
/// for the next junction (free ride), and a sample when none went for
/// 100 ms (spec 6.2.1 O1: a steady 10 Hz with the last inputs repeated).
fn send_steer(time: Res<Time>, link: Res<Link>, mut client: ResMut<ClientState>) {
    // A steering plate's angle as the lean (spec 3.4.3).
    if let Some(line) = client.0.apply_steering_device(time.elapsed_secs_f64()) {
        info!("{line}");
    }
    if let Some(msg) = client.0.steer_message(time.elapsed_secs_f64()) {
        link.send_bytes(msg);
    }
    if let Some(msg) = client.0.turn_message() {
        link.send_bytes(msg);
    }
    if let Some(msg) = client.0.heartbeat() {
        link.send_bytes(msg);
    }
}

/// `ride.edges`: the five ends of the built world nearest to the rider
/// (spec 4.7.5 W3 (a), E5), each with a start 120 m before it on its road
/// (`--free-ride --start X,Z`) and whether that start rides towards it.
fn built_edges(world: &mut World, gpx: Option<std::path::PathBuf>) -> Result<String, String> {
    let c = ride(world)?;
    let net = c.free_network().ok_or("free ride only")?.clone();
    let view = world.resource::<RideView>();
    let at = view
        .riders
        .first()
        .and_then(|r| {
            view.paths
                .get(&r.id)
                .map(|p| ocw_world::Track::sample(p.as_ref(), r.state.distance).position)
        })
        .map_or([0.0, 0.0], |p| [p[0], p[2]]);
    let near = net.built_edges_near(at, 5);
    if near.is_empty() {
        return Ok("no end of the built world in this road network".into());
    }
    if let Some(file) = gpx {
        let proj = world
            .get_resource::<FreeRideSetup>()
            .map(|f| f.projection)
            .ok_or("no projection (free ride on a world only)")?;
        let points = edge_trial_gpx(&net, proj, near[0].0);
        std::fs::write(
            &file,
            ocw_world::gpx::Gpx::to_text("Ada's ride to the edge", &points),
        )
        .map_err(|e| format!("{}: {e}", file.display()))?;
        return Ok(format!("{}: {} points", file.display(), points.len()));
    }
    let lines: Vec<String> = near
        .iter()
        .map(|&(v, d)| {
            let q = net.graph().vertices[v.0 as usize];
            let Some(&e) = net.edges_at(v).first() else {
                return format!("{:.0},{:.0}: {d:.0} m", q[0], q[1]);
            };
            let g = net.geometry(e);
            let edge = net.edge(e);
            let towards = edge.to == v;
            let s = if towards {
                (g.length() - 120.0).max(0.0)
            } else {
                g.length().min(120.0)
            };
            let start = g.point_at(s);
            format!(
                "{:.0},{:.0}: {d:.0} m, {}; start {:.0},{:.0} ({})",
                q[0],
                q[1],
                edge.name.as_deref().unwrap_or("unnamed road"),
                start[0],
                start[2],
                if towards {
                    "rides towards it"
                } else {
                    "rides away: U-turn first"
                }
            )
        })
        .collect();
    let mut lines = lines;
    lines.extend(junctions_leading_out(&net, at, 5));
    Ok(lines.join("\n"))
}

/// The nearest junctions (three or more roads) with an exit that leads
/// only out of the built world (spec 4.7.5 E5: drawn dimmed in the fan),
/// each with a start 110 m back on a road that arrives there and does not
/// lead out itself – for the tests' pictures.
fn junctions_leading_out(net: &Arc<RoadNetwork>, at: [f64; 2], n: usize) -> Vec<String> {
    let g = net.graph();
    let mut found: Vec<(f64, String)> = Vec::new();
    for (i, q) in g.vertices.iter().enumerate() {
        let v = ocw_world::graph::VertexId(i as u32);
        let at_v = net.edges_at(v);
        if at_v.len() < 3 {
            continue;
        }
        for &e in at_v {
            let edge = net.edge(e);
            // `--start` rides forwards along the edge (`start_near`): only
            // edges that arrive forwards, long enough to see the fan come.
            let geo = net.geometry(e);
            let len = geo.length();
            if edge.to != v || edge.from == v || len < 130.0 {
                continue;
            }
            let (a, b) = (geo.point_at(len - 1.0), geo.point_at(len));
            let heading = [b[0] - a[0], b[2] - a[2]];
            let exits = net.exits(v, Some((e, true)), heading);
            // An exit leading out ahead (not a sharp turn back), so the
            // fan shows it beside the others.
            let out_ahead = exits
                .iter()
                .find(|x| x.not_built && x.angle_deg.abs() < 100.0)
                .map(|x| x.angle_deg);
            if let Some(angle) = out_ahead
                && !exits.iter().all(|x| x.not_built)
            {
                let start = geo.point_at(len - 110.0);
                let d = (q[0] - at[0]).hypot(q[1] - at[1]);
                found.push((
                    d,
                    format!(
                        "junction {:.0},{:.0}: {d:.0} m, {} of {} exits not built (one at {angle:.0}°); start {:.0},{:.0} on {}",
                        q[0],
                        q[1],
                        exits.iter().filter(|x| x.not_built).count(),
                        exits.len(),
                        start[0],
                        start[2],
                        edge.name.as_deref().unwrap_or("unnamed road"),
                    ),
                ));
                break;
            }
        }
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.into_iter().take(n).map(|(_, l)| l).collect()
}

/// A test GPX at the end of the built world `v` (spec 4.7.5 E5; for the
/// tests' pictures of the GPX gap): about 2.5 km of road inside to `v`,
/// a loop of 3 km beyond it (not built) back to `v`, and the same road
/// back in.
fn edge_trial_gpx(
    net: &Arc<RoadNetwork>,
    proj: ocw_world::geo::Projection,
    v: ocw_world::graph::VertexId,
) -> Vec<ocw_world::gpx::GpxPoint> {
    let e = net.edges_at(v)[0];
    let forward = net.edge(e).from == v;
    let len = net.geometry(e).length();
    let start = ocw_world::RidePath::start(
        net.clone(),
        e,
        if forward { 0.0 } else { len },
        forward,
        0.0,
        0,
    );
    let path = start.preview(0.0, 2500.0, None).unwrap_or(start);
    let end = path
        .turnaround_ahead(0.0)
        .map_or(path.end_m(), |(at, _)| at)
        .min(2500.0);
    // Inward from the edge, every 20 m.
    let inward: Vec<[f64; 2]> = (0..=(end / 20.0) as usize)
        .map(|k| {
            let p = ocw_world::Track::sample(&path, k as f64 * 20.0).position;
            [p[0], p[2]]
        })
        .collect();
    let q = net.graph().vertices[v.0 as usize];
    let out = match inward.get(1) {
        Some(b) => {
            let (dx, dz) = (q[0] - b[0], q[1] - b[1]);
            let l = dx.hypot(dz).max(1e-6);
            [dx / l, dz / l]
        }
        None => [1.0, 0.0],
    };
    let side = [-out[1], out[0]];
    let mut lp: Vec<[f64; 2]> = Vec::new();
    for (a, b, n) in [
        ([0.0, 0.0], [3000.0, 0.0], 60),
        ([3000.0, 0.0], [3000.0, 1000.0], 20),
        ([3000.0, 1000.0], [0.0, 0.0], 64),
    ] {
        for k in 1..=n {
            let t = f64::from(k) / f64::from(n);
            let (u, w) = (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t);
            lp.push([
                q[0] + out[0] * u + side[0] * w,
                q[1] + out[1] * u + side[1] * w,
            ]);
        }
    }
    let mut pts: Vec<[f64; 2]> = inward.iter().rev().copied().collect();
    pts.extend(lp);
    pts.extend(inward.iter().skip(1));
    pts.into_iter()
        .map(|p| {
            let (lat, lon) = proj.unproject(p);
            ocw_world::gpx::GpxPoint {
                lat,
                lon,
                ele: None,
            }
        })
        .collect()
}

/// Free ride: a U-turn (key U, console `ride.uturn`); sends it to the server.
pub fn u_turn(world: &mut World) -> Result<String, String> {
    let now = world.resource::<Time>().elapsed_secs_f64();
    let msg = ride_mut(world)?.0.u_turn(now);
    match msg {
        Some(m) => {
            ride_link(world)?.send_bytes(m);
            Ok("U-turn".into())
        }
        None => Err("no U-turn possible (free ride only, at most every 10 s)".into()),
    }
}

/// Route ride: back to the route (key J, console `ride.rejoin`).
pub fn rejoin_route(world: &mut World) -> Result<String, String> {
    let msg = ride_mut(world)?.0.rejoin_route()?;
    let road = ride_mut(world)?.0.rejoining_road();
    ride_link(world)?.send_bytes(msg);
    Ok(if road {
        "returning to the road"
    } else {
        "rejoining the route"
    }
    .into())
}

/// What else the view needs: the loading notice, the camera shake setting
/// and the accessibility options (reduced motion), and the drawn world's
/// frame (spec 4.7.5 E3 part 2: the view is written in drawn metres).
type ViewOptions<'w> = (
    Option<Res<'w, crate::ride::Loading>>,
    Option<Res<'w, crate::camera_path::CameraShake>>,
    Option<Res<'w, ocw_render::access::Accessibility>>,
    Option<ResMut<'w, ocw_render::drawn::DrawnFrame>>,
);

pub(crate) fn update_view(
    time: Res<Time>,
    fixed: Res<Time<Fixed>>,
    client: Res<ClientState>,
    link: Res<LinkNotice>,
    session: Option<Res<SessionStart>>,
    (loading, shake, access, drawn): ViewOptions,
    mut view: ResMut<RideView>,
) {
    let now = time.elapsed_secs_f64();
    // The same view as the browser app's (shared: `ocw_client::view`).
    ocw_client::view::fill(
        &mut view,
        &client.0,
        now,
        now - session.map_or(0.0, |s| s.0),
        fixed.overstep_fraction_f64(),
        ocw_client::view::Notices {
            link: link.0.as_deref(),
            loading: loading.as_ref().and_then(|l| l.0.as_deref()),
        },
        // Reduced motion (spec §3.2.1 M9): no shake.
        shake.is_none_or(|s| s.0) && !access.is_some_and(|a| a.reduced_motion),
    );
    // From the session's metres into the drawn ones (the ride frame past
    // a zone seam, spec 4.7.5 E3 part 2).
    if let Some(mut d) = drawn {
        d.map_fill(&mut view);
    }
}

/// `dev.bot_bike` (spec §14 Phase 4, W3): a stock and an upgraded bot
/// side by side for comparisons (the sprint scene).
fn bot_bike_command() -> Command {
    Command::new("dev.bot_bike")
        .about("Give a bot a bike and parts, a steady power, a lane and a name (compare builds)")
        .arg(
            Arg::new("bot")
                .required(true)
                .value_parser(value_parser!(u32))
                .help("The bot's rider id (bots get 1, 2, ... before you join)"),
        )
        .arg(Arg::new("bike").long("bike").help(
            "Physics profile (road, road-aero, road-climbing, tt, gravel, mtb; default: keep)",
        ))
        .arg(
            Arg::new("parts")
                .long("parts")
                .num_args(1..)
                .help("Catalogue part ids (assets/parts.toml); none: the stock bike"),
        )
        .arg(
            Arg::new("best")
                .long("best")
                .action(clap::ArgAction::SetTrue)
                .conflicts_with("parts")
                .help("The fastest part of every slot for the bike (the capped best build)"),
        )
        .arg(
            Arg::new("power")
                .long("power")
                .value_parser(value_parser!(f32))
                .help("Steady power (W)"),
        )
        .arg(
            Arg::new("lane")
                .long("lane")
                .allow_negative_numbers(true)
                .value_parser(value_parser!(f32))
                .help("Fixed lane (m right of the riding line, spec 5.2.1)"),
        )
        .arg(Arg::new("name").long("name").help("A new name tag"))
}

fn run_bot_bike(world: &mut World, m: &clap::ArgMatches) -> Result<String, String> {
    let link = ride_link(world)?;
    let bike = m.get_one::<String>("bike").cloned().unwrap_or_default();
    let mut parts: Vec<String> = m
        .get_many::<String>("parts")
        .map(|v| v.cloned().collect())
        .unwrap_or_default();
    if m.get_flag("best") {
        let profile = ocw_core::ProfileId::parse(&bike).unwrap_or_default();
        parts = ocw_sim::build::best_parts(ocw_sim::PartTable::shipped(), profile);
    }
    link.send_bytes(ClientCore::bot_bike_message(v1::BotBike {
        rider_id: *m.get_one::<u32>("bot").expect("required"),
        bike_profile: bike,
        parts,
        power_w: m.get_one::<f32>("power").copied(),
        lane_m: m.get_one::<f32>("lane").copied(),
        name: m.get_one::<String>("name").cloned().unwrap_or_default(),
    }));
    // The server answers with the build's effect.
    Ok(String::new())
}

fn register_commands(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::Dev,
        bot_bike_command(),
        run_bot_bike,
    ))
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("teleport")
            .about("Move the local rider to a distance on the route (km)")
            .arg(Arg::new("km").required(true).value_parser(value_parser!(f64))),
        |world, m| {
            let km = *m.get_one::<f64>("km").expect("required");
            ride_link(world)?.send(C::Dev(v1::DevCommand {
                cmd: Some(v1::dev_command::Cmd::TeleportDistanceM(km * 1000.0)),
            }));
            // The server confirms; the prediction snaps on the next snapshot.
            Ok(String::new())
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("net.stats")
            .about("Show connection statistics (json: the network's numbers as one line, spec 6.2.1 N12)")
            .arg(Arg::new("format").value_parser(["json"])),
        |world, m| {
            if m.get_one::<String>("format").is_some() {
                let now = world.resource::<Time>().elapsed_secs_f64();
                let c = ride(world)?;
                return Ok(format!("NET-JSON {}", c.net_json(now)));
            }
            let mode = match &*ride_link(world)?.server.lock().expect("not poisoned") {
                ServerLink::Threaded(_) => "local (in-process thread)".to_owned(),
                ServerLink::Stepped(_) => "local (stepped, frame capture)".to_owned(),
                ServerLink::Remote(c) => format!(
                    "remote, QUIC: {}{}",
                    match c.status() {
                        LinkStatus::Connecting => "connecting".to_owned(),
                        LinkStatus::Connected { datagrams: true } => "connected (datagrams)".to_owned(),
                        LinkStatus::Connected { datagrams: false } => "connected (stream only)".to_owned(),
                        LinkStatus::Closed(r) => format!("closed: {r}"),
                    },
                    c.rtt()
                        .map(|r| format!(", rtt {:.1} ms", r.as_secs_f64() * 1000.0))
                        .unwrap_or_default()
                ),
            };
            let c = ride(world)?;
            let s = c.stats();
            Ok(format!(
                "server: {}\nrider: {}\nmessages in: {} ({} malformed)\nsnapshots: {} (last server tick {}, {} out of order)\nsamples out: {}\nprediction error at last snapshot: {:.3} m\n{}",
                mode,
                c.rider_id().map(|r| r.to_string()).unwrap_or("-".into()),
                s.messages_in,
                s.malformed,
                s.snapshots,
                s.last_snapshot_tick,
                s.stale_snapshots,
                s.samples_out,
                c.prediction_error(),
                // Spec 6.2.1: playback, the own offset, the protocol half.
                c.sync_report()
            ) + "\n" + &c.net_overlay_text(world.resource::<Time>().elapsed_secs_f64()))
        },
    ))
    // `rider.gps` is shared (ocw_render::console, spec 3.40).
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("rider.steer")
            .about("Steer to a lateral position on the road in metres (positive = right; or use the arrow keys)")
            .arg(
                Arg::new("metres")
                    .required(true)
                    .allow_negative_numbers(true)
                    .value_parser(value_parser!(f64)),
            ),
        |world, m| {
            let target = *m.get_one::<f64>("metres").expect("required");
            let mut c = ride_mut(world)?;
            c.0.steer_to(target);
            match c.0.lateral_target() {
                Some(t) => Ok(format!("steering to {t:+.1} m")),
                None => Err("not riding yet".into()),
            }
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("rider.lean")
            .about("Lean into a curve by DEGREES (positive = right, 0 = straighten up; like the arrow keys)")
            .arg(
                Arg::new("degrees")
                    .required(true)
                    .allow_negative_numbers(true)
                    .value_parser(value_parser!(f64)),
            ),
        |world, m| {
            let deg = *m.get_one::<f64>("degrees").expect("required");
            let mut c = ride_mut(world)?;
            c.0.set_lean(deg.to_radians());
            match c.0.lean() {
                Some(l) => Ok(format!("leaning {:+.0}°", l.to_degrees())),
                None => Err("not riding yet".into()),
            }
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("rider.autodrive")
            .about("Autodrive on (keeps to the middle of the road) or off (steer by leaning; key A)")
            .arg(Arg::new("on").required(true).value_parser(["on", "off"])),
        |world, m| {
            let on = m.get_one::<String>("on").expect("required") == "on";
            let mut c = ride_mut(world)?;
            if c.0.rider_id().is_none() {
                return Err("not riding yet".into());
            }
            c.0.set_autodrive(on);
            Ok(format!("autodrive {}", if on { "on" } else { "off" }))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("rider.wild")
            .about(
                "Wild mode on or off (W). Ride without a route. Events require host permission. A returns to the road.",
            )
            .arg(Arg::new("on").required(true).value_parser(["on", "off"])),
        |world, m| {
            let on = m.get_one::<String>("on").expect("required") == "on";
            let mut client = ride_mut(world)?;
            client.0.set_wild(on);
            if client.0.wild() != on {
                return Err(client.0.key_hint().unwrap_or("Return to the road with A or J first").into());
            }
            Ok(client.0.wild_status().into())
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("rider.state").about("Print the local rider's state"),
        |world, _| {
            let c = ride(world)?;
            let s = c.state();
            // Where the rider is in the world (x, z, local metres) and the
            // way they travel (degrees from +x towards +z).
            let p = c.track().sample(s.distance);
            let at = p.offset_position(s.lateral_offset);
            let (sn, cs) = s.heading.sin_cos();
            let dir = [
                p.direction[0] * cs - p.direction[1] * sn,
                p.direction[0] * sn + p.direction[1] * cs,
            ];
            Ok(format!(
                "distance {:.1} m, speed {:.2} km/h, power {:.0} W, grade {:+.1} %, lateral {:+.2} m, heading {:+.1}°, at {:.2},{:.2}, travel {:+.1}°{}",
                s.distance,
                s.speed * 3.6,
                c.power_w(),
                p.grade * 100.0,
                s.lateral_offset,
                s.heading.to_degrees(),
                at[0],
                at[2],
                dir[1].atan2(dir[0]).to_degrees(),
                if c.off_road_now() { ", off the road" } else { "" }
            ))
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.turn")
            .about("Choose the exit at the next junction (free ride): left, right, straight, default, + / - (one exit right / left) or the exit's number from the left (0, 1, ...)")
            .arg(Arg::new("exit").required(true).allow_hyphen_values(true)),
        |world, m| {
            let exit = m.get_one::<String>("exit").expect("required").clone();
            let mut c = ride_mut(world)?;
            let said = match exit.as_str() {
                "+" => c.0.turn(1),
                "-" => c.0.turn(-1),
                "default" => c.0.clear_exit(),
                "left" | "right" | "straight" => c.0.choose_direction(&exit),
                n => match n.parse::<usize>() {
                    Ok(i) => c.0.choose_exit(i),
                    Err(_) => return Err(format!("unknown exit {n:?}")),
                },
            };
            said.ok_or_else(|| "no such exit, or no junction ahead (free ride only)".into())
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.uturn").about("Turn round (free ride; key U)"),
        |world, _| u_turn(world),
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.edges")
            .about("Free ride on a grid world: the nearest ends of the built world (spec 4.7.5 E5) - where, how far, which road")
            .arg(
                Arg::new("gpx")
                    .long("gpx")
                    .value_parser(value_parser!(std::path::PathBuf))
                    .help("Write a test GPX to FILE: the road to the nearest end, 3 km beyond it (not built) and back"),
            ),
        |world, m| {
            let gpx = m.get_one::<std::path::PathBuf>("gpx").cloned();
            built_edges(world, gpx)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.rejoin")
            .about("Route ride: back to the route after leaving it (key J; the shortest way to it is added)"),
        |world, _| rejoin_route(world),
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.route").about("Route ride: the route's name, progress and whether you are on it"),
        |world, _| {
            let c = ride(world)?;
            if c.guidance_suspended() {
                return Ok("Wild mode. No active route.".into());
            }
            c.route_status()
                .map(|s| match c.on_route() {
                    Some(false) => format!("{s}\nride.rejoin (key J) returns to the route"),
                    _ => s,
                })
                .ok_or_else(|| "not riding a route (--world PKG --route NAME or --route-gpx FILE)".into())
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("ride.junction").about("Show the next junction's exits (free ride)"),
        |world, _| {
            let c = ride(world)?;
            let Some(j) = c.junction_view() else {
                return Ok("no junction ahead within the look-ahead".into());
            };
            let mut s = format!(
                "junction in {:.0} m{}:",
                j.distance_m,
                if j.locked { " (locked)" } else { "" }
            );
            for (i, e) in j.exits.iter().enumerate() {
                s.push_str(&format!(
                    "\n {i}: {:+4.0} deg  {}{}{}",
                    e.angle_deg,
                    e.name,
                    if i == j.selected { "  <- selected" } else { "" },
                    if j.route == Some(i) {
                        "  (route)"
                    } else if i == j.default {
                        "  (default)"
                    } else {
                        ""
                    }
                ));
            }
            Ok(s)
        },
    ))
    .console_command(ConsoleCommand::new(
        Permission::Dev,
        Command::new("teleport.xz")
            .about("Free ride: move to the road nearest local x / z (metres)")
            .arg(
                Arg::new("x")
                    .required(true)
                    .allow_negative_numbers(true)
                    .value_parser(value_parser!(f64)),
            )
            .arg(
                Arg::new("z")
                    .required(true)
                    .allow_negative_numbers(true)
                    .value_parser(value_parser!(f64)),
            ),
        |world, m| {
            let x = *m.get_one::<f64>("x").expect("required");
            let z = *m.get_one::<f64>("z").expect("required");
            ride_link(world)?.send(C::Dev(v1::DevCommand {
                cmd: Some(v1::dev_command::Cmd::TeleportPoint(v1::TeleportPoint {
                    x_m: x,
                    z_m: z,
                })),
            }));
            Ok(String::new())
        },
    ));
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::{Duration, Instant};

    use clap::Parser;
    use ocw_render::console::ConsoleCorePlugin;

    use super::*;

    fn app() -> App {
        app_with(&[])
    }

    fn app_with(extra: &[&str]) -> App {
        let mut argv = vec!["ocw-desktop", "--bots", "0", "--power", "150", "--virtual"];
        argv.extend_from_slice(extra);
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .insert_resource(Args::parse_from(argv))
            .insert_resource(RideView::new(Route::test_loop()))
            .insert_resource(Ghosts(None))
            .add_plugins((
                ConnectionPlugin {
                    route: Route::test_loop(),
                },
                crate::devices::DevicesPlugin,
            ));
        app
    }

    fn run(app: &mut App, line: &str) -> Vec<String> {
        app.world_mut().resource_mut::<ConsoleState>().queue(line);
        app.update();
        app.world().resource::<ConsoleState>().log().to_vec()
    }

    /// Updates the app until `done` holds or the timeout expires.
    fn update_until(app: &mut App, done: impl Fn(&ClientCore) -> bool) -> bool {
        update_until_world(app, |w| done(&w.resource::<ClientState>().0))
    }

    /// The same with the whole world (the console's log, the client).
    /// Wall time, generous: the local server's thread may wait long for a
    /// core on a loaded build machine; a run that works returns at once.
    fn update_until_world(app: &mut App, done: impl Fn(&World) -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(30) {
            app.update();
            if done(app.world()) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    /// A networked game server on 127.0.0.1 (ephemeral port) with `bots`
    /// test riders, run like `ocw-server --listen` until `stop` is set.
    pub(crate) fn remote_server(
        bots: u32,
    ) -> (
        std::net::SocketAddr,
        String,
        Arc<std::sync::atomic::AtomicBool>,
        std::thread::JoinHandle<()>,
    ) {
        use ocw_server::net::{NetServer, ServerIdentity};
        use std::sync::atomic::{AtomicBool, Ordering};
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let thread = std::thread::spawn(move || {
            let id = ServerIdentity::self_signed().unwrap();
            let mut net = NetServer::bind("127.0.0.1:0".parse().unwrap(), &id).unwrap();
            tx.send((net.local_addr(), net.fingerprint().to_owned()))
                .unwrap();
            let mut game = ocw_server::GameServer::new(
                Route::test_loop(),
                ocw_server::ServerConfig {
                    bots,
                    ..Default::default()
                },
            );
            while !s.load(Ordering::SeqCst) {
                net.pump(&mut game);
                // It has no world packages (`ocw-server`'s refusal).
                if let Some(req) = game.take_world_switch() {
                    let why = format!("no world {:?} (known: none)", req.world);
                    net.send_to(&[req.conn], &ocw_server::result_message(false, why));
                }
                let out = game.tick();
                net.broadcast(&game, &out);
                std::thread::sleep(Duration::from_millis(20));
            }
            net.shutdown();
        });
        let (addr, fp) = rx.recv_timeout(Duration::from_secs(60)).unwrap();
        (addr, fp, stop, thread)
    }

    #[test]
    fn rides_on_a_remote_server_and_survives_its_end() {
        let (addr, fp, stop, thread) = remote_server(3);
        let addr = addr.to_string();
        let mut app = app_with(&["--route", "loop", "--server", &addr, "--server-cert", &fp]);
        // The remote server's bots appear next to the local rider.
        assert!(update_until(&mut app, |c| c.rider_id().is_some()
            && c.stats().snapshots > 3));
        assert!(update_until(&mut app, |_| true));
        let view = app.world().resource::<RideView>();
        assert_eq!(view.riders.len(), 4, "3 remote bots and us");
        assert_eq!(view.notice, None);
        // Remote: no dev commands.
        assert_eq!(
            app.world().resource::<ConsoleState>().permission,
            Permission::User
        );
        assert!(
            run(&mut app, "net.stats")
                .iter()
                .any(|l| l.contains("remote, QUIC: connected"))
        );
        // The server goes away: the ride goes on and the app rejoins by
        // itself (spec 6.2 *Rejoin*): a HUD line and a console message
        // naming the game server, no panic, no "Disconnected" (the kiosk
        // would restart the app on it).
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        thread.join().unwrap();
        let start = Instant::now();
        while app.world().resource::<RideView>().notice.is_none()
            && start.elapsed() < Duration::from_secs(5)
        {
            app.update();
            std::thread::sleep(Duration::from_millis(10));
        }
        let notice = app.world().resource::<RideView>().notice.clone();
        assert!(
            notice
                .as_deref()
                .is_some_and(|n| n.starts_with("Game server: reconnecting")),
            "{notice:?}"
        );
        let log = app.world().resource::<ConsoleState>().log().to_vec();
        assert!(
            log.iter()
                .any(|l| l.starts_with("game server: connection lost")
                    && l.contains("shutting down")),
            "{log:?}"
        );
        assert!(!log.iter().any(|l| l.contains("Disconnected")), "{log:?}");
        // The app keeps running.
        app.update();
    }

    /// The power keys on a joined server (QUIC, compact snapshots), a
    /// trainer that was sending before the join: the window's ↑ raises the
    /// power the server rides this rider with – as its snapshots say – and
    /// his speed, ↓ takes it back to the legs' own (report of 2026-12-26).
    #[test]
    fn typed_up_and_down_work_on_a_joined_server() {
        use ocw_devices::DeviceEvent;
        use ocw_ui::input_effect as ie;
        let (addr, fp, stop, thread) = remote_server(1);
        let addr = addr.to_string();
        let mut app = app_with(&["--route", "loop", "--server", &addr, "--server-cert", &fp]);
        app.init_resource::<ButtonInput<KeyCode>>()
            .add_plugins((crate::input::InputPlugin, ocw_ui::bindings::BindingsPlugin));
        ie::real_input(&mut app);
        let legs = |app: &mut App, watts: f64, t: f64| {
            let sample = {
                let mut c = app.world_mut().resource_mut::<ClientState>();
                c.0.set_virtual_device(false);
                c.0.on_device_event(DeviceEvent::Power {
                    watts,
                    cadence_rpm: Some(80.0),
                    timestamp: Duration::from_secs_f64(t),
                })
            };
            if let Some(s) = sample {
                app.world().resource::<Link>().send_bytes(s);
            }
        };
        legs(&mut app, 100.0, 0.0);
        assert!(update_until(&mut app, |c| c.rider_id().is_some()
            && c.stats().snapshots > 3));
        legs(&mut app, 100.0, 1.0);
        // What the server says of the own rider: the snapshot's row.
        let served = |c: &ClientCore| c.confirmed_ride().unwrap_or_default();
        assert!(update_until(&mut app, |c| (served(c).0 - 100.0).abs() < 1.0));
        for _ in 0..8 {
            ie::type_key(&mut app, KeyCode::ArrowUp, 1);
        }
        let keys = app.world().resource::<ClientState>().0.key_power_w();
        assert!(keys >= 200.0, "{keys}");
        let v0 = served(&app.world().resource::<ClientState>().0).1;
        assert!(
            update_until(&mut app, |c| (served(c).0 - (100.0 + keys)).abs() < 1.0),
            "the server rides {:?}",
            served(&app.world().resource::<ClientState>().0)
        );
        assert!(update_until(&mut app, |c| served(c).1 > v0 + 0.5));
        for _ in 0..40 {
            if app.world().resource::<ClientState>().0.key_power_w() <= 0.0 {
                break;
            }
            ie::type_key(&mut app, KeyCode::ArrowDown, 1);
        }
        assert!(update_until(&mut app, |c| (served(c).0 - 100.0).abs() < 1.0));
        assert!(!app.world().resource::<ClientState>().0.braking());
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        thread.join().unwrap();
    }

    #[test]
    fn joins_local_server_and_publishes_view() {
        let mut app = app();
        assert!(update_until(&mut app, |c| c.stats().snapshots > 2));
        let view = app.world().resource::<RideView>();
        assert_eq!(view.riders.len(), 1);
        assert!(view.riders[0].is_local);
        assert!(view.local().is_some());
    }

    #[test]
    fn wild_console_cannot_override_the_event_host() {
        let mut app = app();
        assert!(update_until(&mut app, |c| c.rider_id().is_some()));
        run(&mut app, "event race --km 1 --pen 60");
        assert!(update_until(&mut app, |c| c.event_info().is_some()));
        let log = run(&mut app, "rider.wild on");
        assert!(log.iter().any(|l| l.contains("event host")), "{log:?}");
        assert!(!app.world().resource::<ClientState>().0.wild());
        run(&mut app, "event race --km 1 --allow-wild on");
        assert!(update_until(&mut app, |c| c
            .event_info()
            .is_some_and(|e| e.allow_wild)));
        run(&mut app, "rider.wild on");
        assert!(update_until(&mut app, ClientCore::wild));
        assert!(
            run(&mut app, "ride.route")
                .iter()
                .any(|l| l.contains("No active route"))
        );
    }

    #[test]
    fn event_commands_start_show_and_cancel_an_event() {
        let mut app = app();
        assert!(update_until(&mut app, |c| c.rider_id().is_some()));
        let log = run(&mut app, "event race --laps 1 --km 2");
        assert!(
            log.iter().any(|l| l.contains("cannot be used with")),
            "{log:?}"
        );
        assert!(
            run(&mut app, "event status")
                .iter()
                .any(|l| l.starts_with("no event"))
        );
        run(&mut app, "event race --bots 2 --km 0.5");
        assert!(update_until(&mut app, |c| c.event_info().is_some()));
        let log = app.world().resource::<ConsoleState>().log().to_vec();
        assert!(
            log.iter().any(|l| l.contains("race over 0.5 km, 3 riders")),
            "{log:?}"
        );
        let log = run(&mut app, "event status");
        assert!(
            log.iter().any(|l| l.starts_with("Race - 0.5 km")),
            "{log:?}"
        );
        // The HUD gets the countdown.
        app.update();
        let view = app.world().resource::<RideView>();
        assert!(view.event.as_ref().is_some_and(|e| e.countdown.is_some()));
        assert!(
            run(&mut app, "event dismiss")
                .last()
                .unwrap()
                .contains("no results")
        );
        run(&mut app, "event cancel");
        assert!(update_until(&mut app, |c| c.event_info().is_none()));
        assert!(app.world().resource::<RideView>().event.is_none());
    }

    #[test]
    fn dev_commands_need_dev_permission() {
        let mut app = app();
        let log = run(&mut app, "sim.power 300");
        assert!(
            log.last().unwrap().contains("needs Dev permission"),
            "{log:?}"
        );
        let log = run(&mut app, "teleport 1");
        assert!(
            log.last().unwrap().contains("needs Dev permission"),
            "{log:?}"
        );
        // User commands work without Dev.
        assert!(
            run(&mut app, "net.stats")
                .iter()
                .any(|l| l.contains("snapshots"))
        );
        assert!(
            run(&mut app, "rider.state")
                .iter()
                .any(|l| l.starts_with("distance"))
        );
    }

    #[test]
    fn sim_power_and_teleport_reach_trainer_and_server() {
        // A fixed start (0 m): with the random start the rider began within
        // 10 m of 1.5 km about once in 200 runs, the wait for the distance
        // below held before the teleport was even sent, and the server's
        // confirmation was not there yet (the flaky failure of the merge
        // checks, 2026-11-28).
        let mut app = app_with(&["--random-start", "false"]);
        app.world_mut().resource_mut::<ConsoleState>().permission = Permission::Dev;
        assert!(update_until(&mut app, |c| c.rider_id().is_some()));
        assert!(
            run(&mut app, "sim.power 9000")
                .last()
                .unwrap()
                .contains("between -100 and 2500")
        );
        assert_eq!(
            run(&mut app, "sim.power 320").last().unwrap(),
            "virtual power 320 W"
        );
        assert!(update_until(&mut app, |c| (c.power_w() - 320.0).abs() < 1e-6));
        let before = app.world().resource::<ClientState>().0.state().distance;
        assert!(
            before < 1000.0,
            "far from 1.5 km before the teleport: {before}"
        );
        run(&mut app, "teleport 1.5");
        // The server's confirmation is printed to the console, and the
        // rider is there (the snapshot after it).
        let confirmed = |w: &World| {
            w.resource::<ConsoleState>()
                .log()
                .iter()
                .any(|l| l.contains("teleported to 1.500 km"))
        };
        assert!(
            update_until_world(&mut app, confirmed),
            "no confirmation: {:?}",
            app.world().resource::<ConsoleState>().log()
        );
        assert!(update_until(&mut app, |c| (c.state().distance - 1500.0)
            .abs()
            < 10.0));
    }

    /// A crossroads with 300 m arms: west (edge 0, towards the centre),
    /// east (1), north (2, -z) and south (3, +z).
    fn crossroads() -> Arc<RoadNetwork> {
        use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
        let vertices = vec![
            [0.0, 0.0],
            [300.0, 0.0],
            [600.0, 0.0],
            [300.0, -300.0],
            [300.0, 300.0],
        ];
        let edges = [(0u32, 1u32), (1, 2), (1, 3), (1, 4)]
            .iter()
            .enumerate()
            .map(|(k, &(a, b))| Edge {
                id: EdgeId(800 + k as u64),
                from: VertexId(a),
                to: VertexId(b),
                points: vec![vertices[a as usize], vertices[b as usize]],
                class: RoadClass::Tertiary,
                name: Some(format!("Test road {k}")),
                width_m: 6.0,
                bridge: false,
                tunnel: false,
                dead_end_m: None,
                boundary: false,
                oneway: Oneway::No,
                bike: Default::default(),
                osm_way: k as i64,
                profile: Vec::new(),
            })
            .collect();
        Arc::new(RoadNetwork::new(RoadGraph {
            edges,
            vertices,
            boundary_vertices: Default::default(),
        }))
    }

    /// `ride.roundabout_exit` (spec 2.2.1 *Off the roundabout*) through the
    /// plugins the app itself runs: a saved choice goes with the hello (of
    /// a ride and of Ride → Join's probe) to the server's rider, and the
    /// menu's line reaches them during the ride.
    #[test]
    fn the_roundabout_setting_reaches_the_server_rider() {
        use ocw_world::network::ring::RingExit;
        fn on_server(app: &App) -> Option<RingExit> {
            let id = app.world().resource::<ClientState>().0.rider_id()?;
            with_stepped_server(app.world(), |s| s.server().session().roundabout_exit(id))
                .expect("the stepped server")
        }
        let dir = std::env::temp_dir().join("ocw-roundabout-setting-test");
        let dir = dir.to_string_lossy().into_owned();
        let mut saved = ocw_ui::settings::UserSettings {
            settings: Default::default(),
            store: None,
        };
        saved.settings.set("ride.roundabout_exit", "first").unwrap();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                Duration::from_millis(20),
            ))
            .insert_resource(Args::parse_from([
                "ocw-desktop",
                "--bots",
                "0",
                "--virtual",
                "--capture",
                &dir,
            ]))
            .insert_resource(RideView::new(Route::test_loop()))
            .insert_resource(Ghosts(None))
            .insert_resource(saved)
            .insert_resource(FreeRideSetup {
                net: crossroads(),
                start: FreeRideStart {
                    edge: 0,
                    offset_m: 100.0,
                    forward: true,
                },
                projection: ocw_world::geo::Projection::local(47.14, 9.52),
                plan: None,
            })
            .add_plugins(crate::settings::SettingsPlugin)
            .add_plugins((
                ConnectionPlugin {
                    route: Route::test_loop(),
                },
                crate::devices::DevicesPlugin,
            ));
        // Before the first frame: nothing but the start of the session
        // has read the setting yet.
        let client = &app.world().resource::<ClientState>().0;
        assert_eq!(client.roundabout_exit(), RingExit::First, "the ride's");
        let probe = rider_hello(app.world_mut());
        let Ok(C::Hello(probe)) = ocw_protocol::decode_client(&probe) else {
            panic!("a hello");
        };
        assert_eq!(
            probe.roundabout_exit,
            ocw_protocol::roundabout_to_wire(RingExit::First),
            "the probe's"
        );
        for _ in 0..50 {
            app.update();
        }
        assert_eq!(on_server(&app), Some(RingExit::First));
        for exit in [RingExit::Random, RingExit::Straight, RingExit::MainRoad] {
            run(&mut app, &format!("set ride.roundabout_exit {}", exit.id()));
            for _ in 0..5 {
                app.update();
            }
            assert_eq!(on_server(&app), Some(exit));
        }
    }

    /// Bug of 2026-11-30 ("the junction choices did not have an effect")
    /// through the desktop's own glue: the exit key goes through the
    /// `steer` system (`crate::input`), `send_steer` sends the choice to
    /// the local server (stepped, at the fixed 50 Hz), and the rider takes
    /// that exit – the client's prediction and the server alike.
    #[test]
    fn junction_choice_changes_the_path_desktop_keys() {
        use bevy::time::TimeUpdateStrategy;
        fn client(app: &App) -> &ClientCore {
            &app.world().resource::<ClientState>().0
        }
        for (key, want) in [(KeyCode::PageDown, 1.0), (KeyCode::Delete, -1.0)] {
            let dir = std::env::temp_dir().join("ocw-junction-keys-test");
            let dir = dir.to_string_lossy().into_owned();
            let mut app = App::new();
            app.add_plugins((MinimalPlugins, ConsoleCorePlugin, bevy::input::InputPlugin))
                .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                    20,
                )))
                .insert_resource(Args::parse_from([
                    "ocw-desktop",
                    "--bots",
                    "0",
                    "--power",
                    "250",
                    "--virtual",
                    "--capture",
                    &dir,
                ]))
                .insert_resource(RideView::new(Route::test_loop()))
                .insert_resource(Ghosts(None))
                .insert_resource(FreeRideSetup {
                    net: crossroads(),
                    start: FreeRideStart {
                        edge: 0,
                        offset_m: 100.0,
                        forward: true,
                    },
                    projection: ocw_world::geo::Projection::local(47.14, 9.52),
                    plan: None,
                })
                .add_plugins((
                    ConnectionPlugin {
                        route: Route::test_loop(),
                    },
                    crate::devices::DevicesPlugin,
                    crate::input::InputPlugin,
                ));
            let mut fan = false;
            for _ in 0..(60 * 50) {
                app.update();
                if client(&app).junction_view().is_some() {
                    fan = true;
                    break;
                }
            }
            assert!(fan, "{key:?}: no junction ahead");
            ocw_ui::bindings::tap_key(app.world_mut(), key);
            app.update();
            let j = client(&app).junction_view().unwrap();
            assert_eq!(
                j.exits[j.selected].angle_deg.signum(),
                want,
                "{key:?}: {j:?}"
            );
            // Past the junction (its fan gone), then a few seconds along
            // the exit (the arms end 300 m out, in a U-turn).
            for _ in 0..(60 * 50) {
                if client(&app).junction_view().is_none() {
                    break;
                }
                app.update();
            }
            for _ in 0..(3 * 50) {
                app.update();
            }
            let c = client(&app);
            let own = c.rider_id().unwrap();
            let p = c.track().sample(c.state().distance);
            assert!(
                p.direction[0].abs() < 0.05 && p.direction[1] * want > 0.99,
                "{key:?}: the client heads {:?}",
                p.direction
            );
            let link = app.world().resource::<Link>();
            let server = link.server.lock().unwrap();
            let ServerLink::Stepped(s) = &*server else {
                panic!("a stepped server")
            };
            let session = s.server().session();
            let sd = session.rider_state(own).unwrap().distance;
            let sp = session.track(own).sample(sd);
            assert!(
                sp.direction[0].abs() < 0.05 && sp.direction[1] * want > 0.99,
                "{key:?}: the server heads {:?}",
                sp.direction
            );
        }
    }
}
