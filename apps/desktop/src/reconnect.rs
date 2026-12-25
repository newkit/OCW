//! Rejoining a shared ride after a lost connection on the desktop (spec
//! 6.2 *Rejoin*; the state machine is `ocw_client::reconnect`).
//!
//! The remote link ending without the rider asking for it (a timeout, a
//! lost connection, the server shutting down) starts the rejoin: the ride
//! goes on offline in the same session (the client's prediction; the
//! ride time, the FIT recording – with a marker at the drop and at the
//! rejoin – and the HUD stay), the HUD says "Reconnecting …", and tries
//! follow after 1, 2, 4, 8, 16, then every 30 s. A try:
//!
//! 1. fetches the server's join info again when the ride came from one
//!    (`join public`): the new certificate after a restart; another world
//!    there stops the tries and says so (`Disconnected: …`);
//! 2. opens a new connection (the joined link, or `--server`) and swaps it
//!    in as the session's link, the hello carrying the last Welcome's
//!    rejoin token, the rider's name, look and bike;
//! 3. the Welcome ends it ("rejoined …"); a refusal is tried again or
//!    stops the tries (another world or course, sign-in); no answer in
//!    20 s, a closed link or a failed fetch (no network, no DNS) waits for
//!    the next try.
//!
//! Leaving (`leave`), joining another ride or hosting replace the remote
//! link: nothing is retried. `net.reconnect stop` (Ride → *Stop
//! reconnecting*) rides on alone offline; `net.reconnect now` tries at
//! once (also after a stop); `net.reconnect` says where it is.
//!
//! The console's lines are what the kiosk script reads: "game server: connection lost:
//! … reconnecting" while the app rejoins by itself, "Disconnected: …" only
//! when it gave up (the kiosk then restarts the app with fresh join info).

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::public::JoinInfo;
use ocw_client::reconnect::{self, InfoWorld, Phase, Reconnector, Verdict};
use ocw_protocol::join::{JoinLink, LinkTransport};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_server::net::{ClientOptions, LinkStatus, NetClient, ServerTrust};

use crate::Args;
use crate::connection::{ClientState, Link, LinkNotice, ServerLink};

/// The rejoin of this app (see the module docs).
#[derive(Resource, Default)]
pub struct Rejoin {
    pub flow: Reconnector,
    /// The join info the ride came from (`join public`): its URL, the
    /// world it named then and the server its link names (it counts only
    /// while the ride is on that server).
    pub info: Option<(String, InfoWorld, String)>,
    /// The link the ride joined by (Ride → Join, `--join`); `None`: the
    /// options' `--server`.
    pub link: Option<JoinLink>,
    /// The join info being fetched for the try under way.
    fetch: Option<Mutex<Receiver<Result<JoinInfo, String>>>>,
    /// The last rejoin token per server (`JoinLink::server_spec`): a join
    /// of the same server sends it too, so a connection the server has not
    /// dropped yet is taken over instead of holding the name.
    tokens: BTreeMap<String, String>,
}

/// What the client said this frame (set by `connection::poll_server`).
#[derive(Resource, Default)]
pub struct LinkEvents {
    pub joined: bool,
    pub rejected: Option<String>,
}

pub fn build(app: &mut App) {
    app.init_resource::<Rejoin>()
        .init_resource::<LinkEvents>()
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("net.reconnect")
                .about("The rejoin after a lost connection: status (default), stop (ride on alone, offline) or now (try at once)")
                .arg(Arg::new("what").value_parser(["status", "stop", "now"])),
            |world, m| {
                let what = m.get_one::<String>("what").map_or("status", String::as_str);
                command(world, what)
            },
        ));
}

/// `net.reconnect …`.
pub fn command(world: &mut World, what: &str) -> Result<String, String> {
    let now = now_s(world);
    match what {
        "stop" => {
            let flow = &world.resource::<Rejoin>().flow;
            if !flow.active() {
                return Err("not reconnecting".into());
            }
            abort_try(world, "you stopped reconnecting");
            let mut r = world.resource_mut::<Rejoin>();
            r.fetch = None;
            r.flow
                .stop("you stopped reconnecting (Ride -> Join rides with others again)");
            info!("rejoin stopped by the rider");
            Ok("stopped reconnecting: riding on alone (offline)".into())
        }
        "now" => {
            if !world.resource::<Rejoin>().flow.offline() {
                return Err("connected: nothing to reconnect".into());
            }
            world.resource_mut::<Rejoin>().flow.try_now(now);
            Ok("reconnecting now".into())
        }
        _ => Ok(world.resource::<Rejoin>().flow.status_line(now)),
    }
}

fn now_s(world: &World) -> f64 {
    world
        .get_resource::<Time>()
        .map_or(0.0, |t| t.elapsed_secs_f64())
}

/// A new session started (a join, leaving, a ride switch): no rejoin
/// under way; `remote`: it rides on a server, whose link (Ride → Join)
/// and join info are kept, else they and the link's HUD line go.
pub fn on_new_session(world: &mut World, remote: bool) {
    if let Some(mut r) = world.get_resource_mut::<Rejoin>() {
        r.flow.reset();
        r.fetch = None;
        if !remote {
            r.link = None;
            r.info = None;
        }
    }
    // Nothing else takes the old link's line ("reconnecting in 5 s") off the
    // screen, and it hides the loading line and the ride's own notices.
    if !remote && let Some(mut n) = world.get_resource_mut::<LinkNotice>() {
        n.0 = None;
    }
}

/// Ride → Join joined `link` (the session switches to it now): the rejoin
/// will use it.
pub fn joined_link(world: &mut World, link: &JoinLink) {
    if let Some(mut r) = world.get_resource_mut::<Rejoin>() {
        r.link = Some(link.clone());
    }
}

/// The join info URL for the ride's server, if the ride came from one.
fn info_url(r: &Rejoin) -> Option<String> {
    let (url, _, server) = r.info.as_ref()?;
    (r.link.as_ref().map(JoinLink::server_spec).as_ref() == Some(server)).then(|| url.clone())
}

/// The ride joined the public server by its join info (`join public`).
pub fn joined_by_info(world: &mut World, url: &str, info: &JoinInfo) {
    let Ok(link) = JoinLink::parse(&info.link) else {
        return;
    };
    if let Some(mut r) = world.get_resource_mut::<Rejoin>() {
        r.info = Some((url.to_owned(), InfoWorld::of(info), link.server_spec()));
    }
}

/// A join's probe hello with the last rejoin token of that server.
pub fn with_token(world: &World, server: &str, hello: Vec<u8>) -> Vec<u8> {
    use ocw_protocol::v1::client_message::Msg as C;
    let Some(token) = world
        .get_resource::<Rejoin>()
        .and_then(|r| r.tokens.get(server).cloned())
    else {
        return hello;
    };
    match ocw_protocol::decode_client(&hello) {
        Ok(C::Hello(mut h)) => {
            h.rejoin_token = Some(token);
            ocw_protocol::encode(&ocw_protocol::client_message(C::Hello(h)))
        }
        _ => hello,
    }
}

/// The hello for a link's room (spec 6.2 *Rooms*: `room=` of the link;
/// none: the server's room `main`) and its start place (`at=`, spec 4.7.5
/// *A start picked in a room*).
pub fn with_room(link: &JoinLink, hello: Vec<u8>) -> Vec<u8> {
    use ocw_protocol::v1::client_message::Msg as C;
    if link.room.is_none() && link.start.is_none() {
        return hello;
    }
    match ocw_protocol::decode_client(&hello) {
        Ok(C::Hello(mut h)) => {
            if link.room.is_some() {
                h.room.clone_from(&link.room);
            }
            h.start_at = link.start.map(|p| {
                let (lat_deg, lon_deg) = p.lat_lon();
                ocw_protocol::v1::PlaceOnEarth { lat_deg, lon_deg }
            });
            ocw_protocol::encode(&ocw_protocol::client_message(C::Hello(h)))
        }
        _ => hello,
    }
}

/// The room of the ride's server (its link's), for every later hello.
pub fn room(world: &World) -> Option<String> {
    world
        .get_resource::<Rejoin>()
        .and_then(|r| r.link.as_ref()?.room.clone())
}

/// The link of the server the ride is on, if it is on one.
pub fn link(world: &World) -> Option<&JoinLink> {
    world.get_resource::<Rejoin>()?.link.as_ref()
}

/// The server the ride is on, for the console and the token list.
fn server_spec(world: &World) -> String {
    world
        .resource::<Rejoin>()
        .link
        .as_ref()
        .map(JoinLink::server_spec)
        .or_else(|| world.resource::<Args>().server.clone())
        .unwrap_or_default()
}

/// Each frame after the server's messages: the rejoin (see the module docs).
pub fn drive(world: &mut World) {
    if !world.contains_resource::<Rejoin>() {
        return;
    }
    let now = now_s(world);
    let events = std::mem::take(&mut *world.resource_mut::<LinkEvents>());
    let status = {
        let link = world.resource::<Link>();
        let server = link.server.lock().expect("not poisoned");
        match &*server {
            ServerLink::Remote(c) => Some(c.status()),
            _ => None,
        }
    };
    let Some(status) = status else {
        // Not on a remote server (alone, hosting, left): nothing to rejoin.
        if world.resource::<Rejoin>().flow.offline() {
            on_new_session(world, false);
        }
        return;
    };
    // The token of this server, for a later join of it.
    if events.joined
        && let Some(token) = world
            .resource::<ClientState>()
            .0
            .rejoin_token()
            .map(str::to_owned)
    {
        let server = server_spec(world);
        world.resource_mut::<Rejoin>().tokens.insert(server, token);
    }
    let phase = world.resource::<Rejoin>().flow.phase().clone();
    match phase {
        Phase::Online => {
            if let LinkStatus::Closed(reason) = status {
                lost(world, &reason, now);
            }
        }
        Phase::Waiting { .. } => {
            if let Some(attempt) = world.resource_mut::<Rejoin>().flow.due(now) {
                start_try(world, attempt);
            }
        }
        Phase::Trying { .. } => trying(world, status, events, now),
        Phase::Stopped { .. } => {}
    }
    let notice = world.resource::<Rejoin>().flow.notice(now);
    if let Some(n) = notice {
        world.resource_mut::<LinkNotice>().0 = Some(n);
    }
}

/// The link ended unexpectedly.
fn lost(world: &mut World, reason: &str, now: f64) {
    if !world.resource_mut::<Rejoin>().flow.on_lost(reason, now) {
        return;
    }
    world.resource_mut::<ClientState>().0.on_link_lost();
    if let Some(mut rec) = world.get_resource_mut::<crate::recording::Recording>() {
        rec.recorder.mark_connection(true, now);
    }
    let line = format!("game server: connection lost: {reason} - reconnecting (riding on offline)");
    warn!("{line}");
    world.resource_mut::<ConsoleState>().print(line);
}

/// Starts try `attempt`: the join info first where there is one.
fn start_try(world: &mut World, attempt: u32) {
    info!(attempt, "game server: rejoin, trying");
    let info_url = info_url(world.resource::<Rejoin>());
    if let Some(url) = info_url {
        let fetch = world
            .get_resource::<crate::ride::public::PublicFetcher>()
            .cloned()
            .unwrap_or_default();
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("ocw-rejoin-info".into())
            .spawn(move || {
                let got = (fetch.0)(&url)
                    .and_then(|t| JoinInfo::parse(&t).map_err(|e| format!("join info {url}: {e}")));
                let _ = tx.send(got);
            });
        match spawned {
            Ok(_) => world.resource_mut::<Rejoin>().fetch = Some(Mutex::new(rx)),
            Err(e) => failed(world, &format!("cannot fetch the join info: {e}")),
        }
        return;
    }
    let link = world.resource::<Rejoin>().link.clone();
    connect(world, link);
}

/// The try under way: the fetch, the new link's answer, its end, the time.
fn trying(world: &mut World, status: LinkStatus, events: LinkEvents, now: f64) {
    // The join info.
    let fetched = world.resource::<Rejoin>().fetch.as_ref().map(|rx| {
        match rx.lock().expect("not poisoned").try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("the join info fetch stopped".into())),
        }
    });
    if let Some(got) = fetched {
        let Some(got) = got else {
            return; // still fetching
        };
        world.resource_mut::<Rejoin>().fetch = None;
        match got {
            Ok(info) => {
                let joined = world
                    .resource::<Rejoin>()
                    .info
                    .as_ref()
                    .map(|(_, w, _)| w.clone());
                if let Some(why) = joined.and_then(|w| reconnect::world_changed(&w, &info)) {
                    give_up(world, &why);
                    return;
                }
                match JoinLink::parse(&info.link) {
                    Ok(l) => {
                        // The server may have a new address too.
                        if let Some(i) = world.resource_mut::<Rejoin>().info.as_mut() {
                            i.2 = l.server_spec();
                        }
                        connect(world, Some(l))
                    }
                    Err(e) => failed(world, &format!("the join info's link: {e}")),
                }
            }
            Err(e) => failed(world, &e),
        }
        return;
    }
    if events.joined {
        let resumed = world.resource::<ClientState>().0.resumed();
        let Some(gap) = world
            .resource_mut::<Rejoin>()
            .flow
            .on_rejoined(resumed, now)
        else {
            return;
        };
        if let Some(mut rec) = world.get_resource_mut::<crate::recording::Recording>() {
            rec.recorder.mark_connection(false, now);
        }
        let line = reconnect::rejoined_console(&server_spec(world), resumed, gap);
        info!("{line}");
        world.resource_mut::<ConsoleState>().print(line);
        return;
    }
    if let Some(reason) = events.rejected {
        match reconnect::verdict(&reason) {
            Verdict::Retry => {
                abort_try(world, "refused");
                failed(world, &format!("refused: {reason}"));
            }
            Verdict::Stop(why) => {
                abort_try(world, "refused");
                give_up(world, &why);
            }
        }
        return;
    }
    if let LinkStatus::Closed(reason) = status {
        // A new certificate and no join info to learn it from: the old
        // link cannot work any more.
        if reconnect::is_certificate_error(&reason)
            && info_url(world.resource::<Rejoin>()).is_none()
        {
            give_up(
                world,
                &format!(
                    "the server's certificate changed ({reason}): join it again with its new link"
                ),
            );
        } else {
            failed(world, &reason);
        }
        return;
    }
    // No handshake within a few seconds: the flow may be lost on the way
    // (a hosting's UDP path); the next try opens a new one sooner than the try's 20 s.
    let since = match world.resource::<Rejoin>().flow.phase() {
        Phase::Trying { since_s, .. } => *since_s,
        _ => now,
    };
    if status == LinkStatus::Connecting
        && now - since > crate::ride::join::HANDSHAKE_RETRY_S[1]
        && world.resource::<Rejoin>().fetch.is_none()
    {
        abort_try(world, "no handshake");
        failed(world, "no answer to the handshake");
        return;
    }
    if world.resource::<Rejoin>().flow.timed_out(now) {
        abort_try(world, "no answer");
        failed(
            world,
            &format!(
                "no answer from the server within {:.0} s",
                reconnect::TRY_TIMEOUT_S
            ),
        );
    }
}

/// The try failed: the next one is scheduled.
fn failed(world: &mut World, why: &str) {
    let now = now_s(world);
    let mut r = world.resource_mut::<Rejoin>();
    r.flow.on_try_failed(why, now);
    let next = match r.flow.phase() {
        Phase::Waiting { at_s, .. } => (at_s - now).max(0.0),
        _ => 0.0,
    };
    info!(%why, next_s = next, "game server: rejoin try failed");
}

/// No more tries: the ride goes on alone; the console says why (the
/// kiosk restarts the app on this line).
fn give_up(world: &mut World, why: &str) {
    world.resource_mut::<Rejoin>().flow.stop(why);
    let line = format!("game server: Disconnected: {why}");
    warn!("{line}");
    world.resource_mut::<ConsoleState>().print(line);
}

/// Ends the connection of the try under way (it must not join after a
/// stop); the session keeps the closed link.
fn abort_try(world: &mut World, reason: &str) {
    let link = world.resource::<Link>();
    if let ServerLink::Remote(c) = &mut *link.server.lock().expect("not poisoned")
        && !matches!(c.status(), LinkStatus::Closed(_))
    {
        c.abort(reason);
    }
}

/// How the link's server is trusted (as Ride → Join does).
fn trust_of(link: &JoinLink, loopback: bool) -> Result<ServerTrust, String> {
    match &link.cert {
        Some(c) => Ok(ServerTrust::Pinned(
            ocw_server::net::tls::parse_fingerprint(c)?,
        )),
        None if loopback => Ok(ServerTrust::InsecureLoopback),
        None => Err(link.check_trust().err().unwrap_or_default()),
    }
}

/// Opens a connection to `link` (QUIC or WebTransport).
pub fn open(link: &JoinLink) -> Result<NetClient, String> {
    match link.transport {
        LinkTransport::Quic => {
            let (addr, name) = ocw_server::net::resolve(&link.server_spec())?;
            let trust = trust_of(link, addr.ip().is_loopback())?;
            NetClient::connect(addr, &name, &trust, ClientOptions::default())
        }
        LinkTransport::WebTransport => {
            let trust = trust_of(link, link.is_loopback())?;
            NetClient::connect_web(&link.web_url(), &trust, ClientOptions::default())
        }
    }
}

/// Opens `--server` (the options) again.
fn open_args(args: &Args) -> Result<NetClient, String> {
    let spec = args.server.as_deref().ok_or("no server")?;
    let (addr, name) = ocw_server::net::resolve(spec)?;
    let trust = ServerTrust::for_server(addr, args.server_cert.as_deref(), args.insecure_dev)?;
    NetClient::connect(addr, &name, &trust, ClientOptions::default())
}

/// Opens the try's connection and makes it the session's link: the hello
/// (with the rejoin token and a fresh access token) and the rider's rules
/// go first.
fn connect(world: &mut World, link: Option<JoinLink>) {
    let opened = match &link {
        Some(l) => open(l),
        None => open_args(world.resource::<Args>()),
    };
    let client = match opened {
        Ok(c) => c,
        // No address (DNS), a bad link: the next try.
        Err(e) => {
            failed(world, &e);
            return;
        }
    };
    if let Some(l) = &link {
        // A new certificate from the join info: the session's options too.
        let mut args = world.resource_mut::<Args>();
        args.server = Some(l.server_spec());
        args.server_cert = l.cert.clone();
        args.insecure_dev = l.cert.is_none();
        world.resource_mut::<Rejoin>().link = link.clone();
    }
    let token = crate::account::access_token(world);
    let hello = {
        let mut c = world.resource_mut::<ClientState>();
        c.0.set_access_token(token);
        c.0.hello()
    };
    client.send(hello);
    let rules = world
        .get_resource::<crate::collisions::CollisionSettings>()
        .copied()
        .unwrap_or_default();
    for m in [rules.rules_message(), rules.damage_message()]
        .into_iter()
        .flatten()
    {
        client.send(m);
    }
    let old = {
        let link = world.resource::<Link>();
        let mut server = link.server.lock().expect("not poisoned");
        std::mem::replace(&mut *server, ServerLink::Remote(Box::new(client)))
    };
    // The old, closed connection is shut down off the frame (it waits a
    // little for its endpoint).
    let _ = std::thread::Builder::new()
        .name("ocw-old-link".into())
        .spawn(move || drop(old));
    info!(server = %server_spec(world), "game server: rejoin, connecting");
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    use clap::Parser;
    use ocw_render::RideView;
    use ocw_render::console::ConsoleCorePlugin;
    use ocw_world::Route;

    use super::*;
    use crate::connection::{ConnectionPlugin, Ghosts, SessionStart};

    #[test]
    fn a_join_of_the_same_server_carries_its_last_token() {
        let mut world = World::new();
        let mut r = Rejoin::default();
        r.tokens.insert("203.0.113.7".into(), "ab12".into());
        world.insert_resource(r);
        let client = ocw_client::client::ClientCore::new(
            Route::test_loop(),
            "Ada Rider",
            Default::default(),
        );
        let hello = client.hello();
        let decode = |b: &[u8]| match ocw_protocol::decode_client(b) {
            Ok(ocw_protocol::v1::client_message::Msg::Hello(h)) => h,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            decode(&with_token(&world, "203.0.113.7", hello.clone()))
                .rejoin_token
                .as_deref(),
            Some("ab12")
        );
        assert_eq!(
            decode(&with_token(&world, "198.51.100.2", hello.clone())).rejoin_token,
            None
        );
        // A link's room (spec 6.2 *Rooms*) goes into the hello, and stays
        // the ride's room for the later hellos.
        let mut link = JoinLink::new("203.0.113.7", 47800);
        assert_eq!(decode(&with_room(&link, hello.clone())).room, None);
        link.room = Some("sunday-ride".into());
        assert_eq!(
            decode(&with_room(&link, hello.clone())).room.as_deref(),
            Some("sunday-ride")
        );
        // And the place picked in it (spec 4.7.5 *A start picked in a
        // room*), in `main` too.
        link.start = ocw_protocol::join::LinkPlace::new(47.14, 9.52);
        for l in [
            link.clone(),
            JoinLink {
                room: None,
                ..link.clone()
            },
        ] {
            let h = decode(&with_room(&l, hello.clone()));
            assert_eq!(h.room, l.room);
            let p = h.start_at.unwrap();
            assert!((p.lat_deg - 47.14).abs() < 1e-5 && (p.lon_deg - 9.52).abs() < 1e-5);
        }
        assert_eq!(room(&world), None);
        joined_link(&mut world, &link);
        assert_eq!(room(&world).as_deref(), Some("sunday-ride"));
    }

    /// A networked game server on `addr` with its identity kept in `dir`
    /// (a restart keeps the certificate, as the deploy server's data does),
    /// until `stop`.
    struct TestServer {
        addr: SocketAddr,
        fp: String,
        stop: Arc<AtomicBool>,
        joins: Arc<AtomicU32>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl TestServer {
        fn start(addr: &str, dir: &Path) -> Self {
            use ocw_server::net::{NetServer, ServerIdentity};
            let id = ServerIdentity::load_or_create(dir).unwrap();
            let addr: SocketAddr = addr.parse().unwrap();
            // The port of the server before may take a moment to be free.
            let start = Instant::now();
            let mut net = loop {
                match NetServer::bind(addr, &id) {
                    Ok(n) => break n,
                    Err(e) if start.elapsed() < Duration::from_secs(5) => {
                        let _ = e;
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            let (addr, fp) = (net.local_addr(), net.fingerprint().to_owned());
            let stop = Arc::new(AtomicBool::new(false));
            let joins = Arc::new(AtomicU32::new(0));
            let (s, j) = (stop.clone(), joins.clone());
            let thread = std::thread::spawn(move || {
                let mut game = ocw_server::GameServer::new(Route::test_loop(), Default::default());
                while !s.load(Ordering::SeqCst) {
                    net.pump(&mut game);
                    let out = game.tick();
                    // Counted before the welcome leaves: the app may be back
                    // in the ride before this thread runs again.
                    j.store(game.joined().len() as u32, Ordering::SeqCst);
                    net.broadcast(&game, &out);
                    std::thread::sleep(Duration::from_millis(20));
                }
                net.shutdown();
            });
            Self {
                addr,
                fp,
                stop,
                joins,
                thread: Some(thread),
            }
        }

        fn stop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(t) = self.thread.take() {
                t.join().unwrap();
            }
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ocw-rejoin-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn app(extra: &[&str]) -> App {
        let mut argv = vec![
            "ocw-desktop",
            "--bots",
            "0",
            "--power",
            "200",
            "--virtual",
            "--route",
            "loop",
            "--name",
            "Ada Rider",
        ];
        argv.extend_from_slice(extra);
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .insert_resource(crate::Args::parse_from(argv))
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

    /// Updates until `done` or `secs` pass (wall time; generous for loaded
    /// build machines).
    fn until(app: &mut App, secs: u64, done: impl Fn(&World) -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(secs) {
            app.update();
            if done(app.world()) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn log_has(w: &World, s: &str) -> bool {
        w.resource::<ConsoleState>()
            .log()
            .iter()
            .any(|l| l.contains(s))
    }

    fn distance(w: &World) -> f64 {
        w.resource::<ClientState>().0.state().distance
    }

    /// Spec 6.2 *Rejoin*: the server goes away (a restart); the rider
    /// rides on offline with "Reconnecting …" on the HUD, the app tries
    /// again until the server is back and rejoins as the same rider (name,
    /// look, bike) – a new one on the restarted server, said on the HUD –
    /// and the ride's session (its time) goes on.
    #[test]
    fn rejoins_a_restarted_server_and_rides_on() {
        let dir = temp_dir("restart");
        let mut server = TestServer::start("127.0.0.1:0", &dir);
        let addr = server.addr.to_string();
        let mut app = app(&["--server", &addr, "--server-cert", &server.fp]);
        assert!(until(&mut app, 30, |w| w
            .resource::<ClientState>()
            .0
            .stats()
            .snapshots
            > 5));
        let started = app.world().resource::<SessionStart>().0;
        let first = app.world().resource::<ClientState>().0.rider_id();
        assert!(
            app.world()
                .resource::<ClientState>()
                .0
                .rejoin_token()
                .is_some()
        );
        server.stop();
        assert!(until(&mut app, 10, |w| log_has(
            w,
            "game server: connection lost"
        )));
        assert!(
            !log_has(app.world(), "Disconnected:"),
            "the kiosk restarts the app on that line"
        );
        // Riding on offline, the HUD says so.
        let d0 = distance(app.world());
        assert!(until(&mut app, 10, |w| distance(w) > d0 + 2.0));
        let notice = app.world().resource::<RideView>().notice.clone();
        assert!(
            notice
                .as_deref()
                .is_some_and(|n| n.starts_with("Game server: reconnecting")),
            "{notice:?}"
        );
        assert!(app.world().resource::<Rejoin>().flow.offline());
        // A try fails while the server is down; then it is back.
        assert!(until(&mut app, 10, |w| w
            .resource::<Rejoin>()
            .flow
            .last_error()
            .is_some()));
        let mut server = TestServer::start(&addr, &dir);
        assert!(until(&mut app, 40, |w| w.resource::<Rejoin>().flow.rejoins == 1));
        assert!(log_has(app.world(), "rejoined"));
        let c = &app.world().resource::<ClientState>().0;
        assert!(!c.resumed(), "a restarted server has no old rider");
        assert!(c.rider_id().is_some());
        let _ = first;
        assert_eq!(server.joins.load(Ordering::SeqCst), 1);
        assert_eq!(app.world().resource::<SessionStart>().0, started);
        assert!(until(&mut app, 10, |w| w
            .resource::<RideView>()
            .notice
            .as_deref()
            .is_some_and(
                |n| n.starts_with("Game server: rejoined at its start")
            )));
        server.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The ride came from a join info (`join public`): every try fetches
    /// it again – a failing name lookup keeps the tries going – and
    /// another world on the server stops them and says so.
    #[test]
    fn the_join_info_is_fetched_again_and_another_world_stops_the_rejoin() {
        let dir = temp_dir("info");
        let mut server = TestServer::start("127.0.0.1:0", &dir);
        let addr = server.addr.to_string();
        let fp = server.fp.clone();
        let mut app = app(&["--server", &addr, "--server-cert", &fp]);
        assert!(until(&mut app, 30, |w| w
            .resource::<ClientState>()
            .0
            .stats()
            .snapshots
            > 3));
        // As `join public` leaves it.
        let link = format!("ocw://{addr}?cert={fp}&route=loop");
        let info = ocw_client::public::JoinInfo::parse(&format!(
            r#"{{"join": "{link}", "route": "loop"}}"#
        ))
        .unwrap();
        joined_link(app.world_mut(), &JoinLink::parse(&link).unwrap());
        joined_by_info(app.world_mut(), "https://ride.example.org/join.json", &info);
        let answers = Arc::new(std::sync::Mutex::new(vec![
            Err("join info https://ride.example.org/join.json not fetched: failed to lookup address information: Temporary failure in name resolution".to_string()),
            Ok(format!(r#"{{"join": "{link}", "route": "loop"}}"#)),
            Ok(format!(
                r#"{{"join": "{link}", "world": "liechtenstein", "world_version": 14}}"#
            )),
        ]));
        let fetched = Arc::new(AtomicU32::new(0));
        let (a, f) = (answers.clone(), fetched.clone());
        app.insert_resource(crate::ride::public::PublicFetcher(Arc::new(move |_url| {
            f.fetch_add(1, Ordering::SeqCst);
            let mut a = a.lock().unwrap();
            if a.len() > 1 {
                a.remove(0)
            } else {
                a[0].clone()
            }
        })));
        // The server restarts (same certificate).
        server.stop();
        assert!(until(&mut app, 10, |w| log_has(
            w,
            "game server: connection lost"
        )));
        let mut server = TestServer::start(&addr, &dir);
        assert!(until(&mut app, 40, |w| w.resource::<Rejoin>().flow.rejoins == 1));
        assert_eq!(
            fetched.load(Ordering::SeqCst),
            2,
            "a failed lookup, then the info"
        );
        // Lost again: the server now rides another world.
        server.stop();
        assert!(until(&mut app, 40, |w| log_has(
            w,
            "Disconnected: the server now rides"
        )));
        let r = app.world().resource::<Rejoin>();
        assert!(matches!(r.flow.phase(), Phase::Stopped { .. }));
        assert!(
            app.world()
                .resource::<RideView>()
                .notice
                .as_deref()
                .is_some_and(|n| n.starts_with("Game server: offline, riding alone"))
        );
        // No more tries.
        let n = fetched.load(Ordering::SeqCst);
        for _ in 0..50 {
            app.update();
        }
        assert_eq!(fetched.load(Ordering::SeqCst), n);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Stop reconnecting rides on alone; a deliberate leave (the session
    /// goes to a local server) never starts a rejoin.
    #[test]
    fn stopping_and_leaving_start_no_tries() {
        let dir = temp_dir("stop");
        let mut server = TestServer::start("127.0.0.1:0", &dir);
        let addr = server.addr.to_string();
        let mut app = app(&["--server", &addr, "--server-cert", &server.fp]);
        assert!(until(&mut app, 30, |w| w
            .resource::<ClientState>()
            .0
            .rider_id()
            .is_some()));
        assert_eq!(
            command(app.world_mut(), "stop"),
            Err("not reconnecting".into())
        );
        server.stop();
        assert!(until(&mut app, 10, |w| w
            .resource::<Rejoin>()
            .flow
            .active()));
        assert_eq!(
            command(app.world_mut(), "stop").unwrap(),
            "stopped reconnecting: riding on alone (offline)"
        );
        let d0 = distance(app.world());
        assert!(until(&mut app, 10, |w| distance(w) > d0 + 2.0), "rides on");
        assert!(!app.world().resource::<Rejoin>().flow.active());
        // Leaving: a local session; nothing is retried.
        app.world_mut().resource_mut::<crate::Args>().server = None;
        crate::connection::start_session_with(app.world_mut(), Route::test_loop(), false);
        for _ in 0..20 {
            app.update();
        }
        assert!(!app.world().resource::<Rejoin>().flow.offline());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
