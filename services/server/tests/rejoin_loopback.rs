//! Network drops between a QUIC client and a game server over loopback,
//! through a UDP relay that can black-hole the packets (spec 6.2
//! *Rejoin*, 11.4):
//!
//! - a shorter drop is ridden out: the connection stays up (idle timeout
//!   30 s), and both sides hear each other again at once when the network
//!   is back (`net::probe`), not when QUIC's next probe is due;
//! - a drop of 40 s ends the connection on both sides; a rejoin with the
//!   last Welcome's token is a new rider then (the server dropped the old
//!   one);
//! - a drop of the server's packets only: the client gives up after its
//!   idle timeout while the server still hears it, so its rejoin takes the
//!   rider over (same rider id, place) and the old connection is closed.
//!
//! The two long ones take about 40 s each and are `#[ignore]`d in the
//! normal runs: `cargo test -p ocw-server --test rejoin_loopback --
//! --include-ignored` runs them.

use std::collections::VecDeque;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use ocw_protocol::v1::client_message::Msg as C;
use ocw_protocol::v1::server_message::Msg as S;
use ocw_protocol::v1::{self};
use ocw_protocol::{PROTOCOL_VERSION, client_message, decode_server, encode};
use ocw_server::net::{
    ClientOptions, LinkStatus, NetClient, NetServer, ServerIdentity, ServerTrust, Transport,
    WebIdentity,
};
use ocw_server::{GameServer, ServerConfig};
use ocw_world::Route;

/// What the relay lets through.
const PASS: u8 = 0;
/// Nothing either way.
const DROP_ALL: u8 = 1;
/// Nothing from the server to the client.
const DROP_DOWN: u8 = 2;

/// A UDP relay in front of the server: every client address gets its own
/// socket towards the server (a new flow, as a NAT gives one).
struct Relay {
    addr: SocketAddr,
    mode: Arc<AtomicU8>,
    stop: Arc<AtomicBool>,
}

impl Relay {
    fn start(server: SocketAddr) -> Self {
        Self::start_delayed(server, Duration::ZERO)
    }

    /// A relay that hands every packet on after `delay`; what the network
    /// loses it loses when the packet is sent.
    fn start_delayed(server: SocketAddr, delay: Duration) -> Self {
        let front = UdpSocket::bind("127.0.0.1:0").unwrap();
        front
            .set_read_timeout(Some(Duration::from_millis(5)))
            .unwrap();
        let addr = front.local_addr().unwrap();
        let mode = Arc::new(AtomicU8::new(PASS));
        let stop = Arc::new(AtomicBool::new(false));
        let (m, s) = (mode.clone(), stop.clone());
        thread::spawn(move || {
            let mut flows: Vec<(SocketAddr, UdpSocket)> = Vec::new();
            // On their way: due at, flow, to the server?, bytes.
            let mut on_way: VecDeque<(Instant, usize, bool, Vec<u8>)> = VecDeque::new();
            let mut buf = vec![0u8; 65536];
            while !s.load(Ordering::SeqCst) {
                if let Ok((n, from)) = front.recv_from(&mut buf) {
                    let flow = flows.iter().position(|(c, _)| *c == from);
                    let flow = flow.unwrap_or_else(|| {
                        let back = UdpSocket::bind("127.0.0.1:0").unwrap();
                        back.set_nonblocking(true).unwrap();
                        flows.push((from, back));
                        flows.len() - 1
                    });
                    if m.load(Ordering::SeqCst) != DROP_ALL {
                        on_way.push_back((Instant::now() + delay, flow, true, buf[..n].to_vec()));
                    }
                }
                for (flow, (_, back)) in flows.iter().enumerate() {
                    while let Ok((n, _)) = back.recv_from(&mut buf) {
                        if m.load(Ordering::SeqCst) == PASS {
                            let due = Instant::now() + delay;
                            on_way.push_back((due, flow, false, buf[..n].to_vec()));
                        }
                    }
                }
                while on_way.front().is_some_and(|p| p.0 <= Instant::now()) {
                    let (_, flow, up, bytes) = on_way.pop_front().unwrap();
                    let (client, back) = &flows[flow];
                    let _ = match up {
                        true => back.send_to(&bytes, server),
                        false => front.send_to(&bytes, client),
                    };
                }
            }
        });
        Self { addr, mode, stop }
    }

    fn set(&self, mode: u8) {
        self.mode.store(mode, Ordering::SeqCst);
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// A server on loopback; its game loop counts the riders.
struct Server {
    addr: SocketAddr,
    fingerprint: String,
    riders: Arc<std::sync::atomic::AtomicUsize>,
    /// The WebTransport endpoint and its certificate's hash.
    web: (SocketAddr, String),
    /// Messages received from the clients so far.
    messages: Arc<AtomicU64>,
    /// The game's ticks so far.
    ticks: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Server {
    fn start() -> Self {
        Self::start_with(0)
    }

    /// With `bots` riders beside the clients.
    fn start_with(bots: u32) -> Self {
        let id = ServerIdentity::self_signed().unwrap();
        let mut net = NetServer::bind("127.0.0.1:0".parse().unwrap(), &id).unwrap();
        let addr = net.local_addr();
        let fingerprint = net.fingerprint().to_owned();
        let web_id = WebIdentity::generate(ocw_server::unix_now_ms() / 1000).unwrap();
        let web_addr = net
            .listen_webtransport("127.0.0.1:0".parse().unwrap(), web_id, None)
            .unwrap();
        let web = (web_addr, net.web_cert_hash().unwrap());
        let riders = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let messages = Arc::new(AtomicU64::new(0));
        let ticks = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (r, m, t, s) = (
            riders.clone(),
            messages.clone(),
            ticks.clone(),
            stop.clone(),
        );
        let thread = thread::spawn(move || {
            let mut game = GameServer::new(
                Route::test_loop(),
                ServerConfig {
                    bots,
                    ..Default::default()
                },
            );
            while !s.load(Ordering::SeqCst) {
                net.pump(&mut game);
                let heard =
                    [Transport::Quic, Transport::WebTransport].map(|t| net.counters(t).messages_in);
                m.store(heard.iter().sum(), Ordering::SeqCst);
                let out = game.tick();
                t.fetch_add(1, Ordering::SeqCst);
                let directed = game.take_directed();
                net.broadcast(&game, &out);
                net.send_directed(directed, None);
                r.store(game.session().rider_count(), Ordering::SeqCst);
                thread::sleep(Duration::from_millis(20));
            }
            net.shutdown();
        });
        Self {
            addr,
            fingerprint,
            riders,
            web,
            messages,
            ticks,
            stop,
            thread: Some(thread),
        }
    }

    fn riders(&self) -> usize {
        self.riders.load(Ordering::SeqCst)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn hello(name: &str, token: Option<String>) -> Vec<u8> {
    encode(&client_message(C::Hello(v1::Hello {
        protocol_version: PROTOCOL_VERSION,
        display_name: name.into(),
        rejoin_token: token,
        compact_snapshots: true,
        ..Default::default()
    })))
}

fn sample(seq: u32) -> Vec<u8> {
    encode(&client_message(C::Sample(v1::SensorSample {
        seq,
        power_w: Some(250.0),
        ..Default::default()
    })))
}

fn pinned(fingerprint: &str) -> ServerTrust {
    ServerTrust::Pinned(ocw_server::net::tls::parse_fingerprint(fingerprint).unwrap())
}

/// A client through the relay that said hello.
fn connect(relay: &Relay, server: &Server, name: &str, token: Option<String>) -> NetClient {
    let trust = pinned(&server.fingerprint);
    let c = NetClient::connect(relay.addr, "localhost", &trust, ClientOptions::default()).unwrap();
    c.send(hello(name, token));
    c
}

/// Waits up to `secs` for the Welcome; keeps riding (samples) meanwhile.
fn welcome(c: &NetClient, secs: u64) -> v1::Welcome {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        for m in c.receive() {
            if let Ok(S::Welcome(w)) = decode_server(&m) {
                return w;
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("no welcome: {:?}", c.status());
}

/// Snapshots received within `secs`, the own rider's last distance (cm).
fn snapshots(c: &NetClient, rider: u32, secs: f64, seq: &mut u32) -> (usize, Option<i64>) {
    let start = Instant::now();
    let (mut n, mut d) = (0, None);
    while start.elapsed().as_secs_f64() < secs {
        *seq += 1;
        c.send(sample(*seq));
        for m in c.receive() {
            if let Ok(S::Snapshot(s)) = decode_server(&m) {
                n += 1;
                if let Some(me) = s.riders.iter().find(|r| r.rider_id == rider) {
                    d = Some(i64::from(me.distance_cm));
                }
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
    (n, d)
}

/// Who rides through the drop.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Rider {
    /// This version's app.
    App,
    /// An app up to 0.2.16: plain QUIC on its side.
    OlderApp,
    /// Over WebTransport, plain QUIC on its side as a browser's.
    Web,
}

/// How long after a drop each side heard the other again.
#[derive(Debug)]
struct Recovery {
    /// Network back → the first snapshot at the client (s).
    snapshot: Option<f64>,
    /// Network back → the first snapshot made after the drop (s): the
    /// ones that waited in the server's buffer come before it.
    fresh: Option<f64>,
    /// The oldest snapshot that came after the drop: its age then (s).
    oldest_s: f64,
    /// Network back → the first message (an input) at the server (s).
    input: Option<f64>,
    /// Snapshots that came during the drop.
    leaked: usize,
    status: LinkStatus,
    /// When the measurement ended (s after the network was back): both
    /// sides had heard each other, or the connection was gone.
    ended: f64,
}

/// Rides with `bots` others over a relay (`delay` one way), cuts the network for `drop_s`
/// after `ride_s` and measures the time until both sides hear each other
/// again: at most `wait_s`, or until the connection is gone.
fn drop_and_recover(
    rider: Rider,
    bots: u32,
    ride_s: f64,
    drop_s: f64,
    wait_s: f64,
    delay: Duration,
) -> Recovery {
    let server = Server::start_with(bots);
    let options = ClientOptions {
        probe_silent_path: rider == Rider::App,
        ..Default::default()
    };
    let (relay, c) = if rider == Rider::Web {
        let relay = Relay::start_delayed(server.web.0, delay);
        let url = format!("https://127.0.0.1:{}", relay.addr.port());
        let c = NetClient::connect_web(&url, &pinned(&server.web.1), options).unwrap();
        (relay, c)
    } else {
        let relay = Relay::start_delayed(server.addr, delay);
        let trust = pinned(&server.fingerprint);
        let c = NetClient::connect(relay.addr, "localhost", &trust, options).unwrap();
        (relay, c)
    };
    c.send(hello("Ada Rider", None));
    let w = welcome(&c, 20);
    let mut seq = 0;
    let (n, _) = snapshots(&c, w.rider_id, ride_s, &mut seq);
    assert!(n >= 3, "{n} snapshots before the drop");
    relay.set(DROP_ALL);
    let (leaked, _) = snapshots(&c, w.rider_id, drop_s, &mut seq);
    let heard = server.messages.load(Ordering::SeqCst);
    let tick = server.ticks.load(Ordering::SeqCst);
    let back = Instant::now();
    relay.set(PASS);
    let (mut snapshot, mut fresh, mut input) = (None, None, None);
    let mut oldest_s = 0.0f64;
    let mut next_sample = back;
    while (snapshot.is_none() || fresh.is_none() || input.is_none())
        && back.elapsed().as_secs_f64() < wait_s
        && !matches!(c.status(), LinkStatus::Closed(_))
    {
        if Instant::now() >= next_sample {
            next_sample += Duration::from_millis(50);
            seq += 1;
            c.send(sample(seq));
        }
        let t = back.elapsed().as_secs_f64();
        if input.is_none() && server.messages.load(Ordering::SeqCst) > heard {
            input = Some(t);
        }
        for m in c.receive() {
            if let Ok(S::Snapshot(s)) = decode_server(&m) {
                snapshot.get_or_insert(t);
                let age = server.ticks.load(Ordering::SeqCst) as f64 - s.server_tick as f64;
                oldest_s = oldest_s.max(age * ocw_core::SIM_DT);
                if s.server_tick > tick {
                    fresh.get_or_insert(t);
                }
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    Recovery {
        snapshot,
        fresh,
        oldest_s,
        input,
        leaked,
        status: c.status(),
        ended: back.elapsed().as_secs_f64(),
    }
}

/// `n` drops at the same time, each at another moment of the ride (the
/// phase of the snapshots, the inputs and QUIC's timers).
fn drops(
    (rider, bots): (Rider, u32),
    n: usize,
    drop_s: f64,
    wait_s: f64,
    delay: Duration,
) -> Vec<Recovery> {
    let runs: Vec<_> = (0..n)
        .map(|i| {
            let ride_s = 1.0 + 0.137 * i as f64;
            thread::spawn(move || drop_and_recover(rider, bots, ride_s, drop_s, wait_s, delay))
        })
        .collect();
    runs.into_iter().map(|t| t.join().unwrap()).collect()
}

/// The table of spec 6.2 *After a drop*: the recovery times after drops of
/// 1 – 20 s, 20 runs each. `OCW_DROP_DELAY_MS`: the relay's one-way
/// delay; `OCW_DROPS=1,5`: other drop lengths; `OCW_DROP_BOTS`: how many
/// others ride along (larger snapshots); `OCW_DROP_RIDER`: `older` or `web`; `RUST_LOG=quinn_proto=trace` shows what QUIC does meanwhile.
#[test]
#[ignore = "a measurement of some minutes: run by name with --ignored --nocapture"]
fn measure_the_recovery_after_drops() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_thread_names(true)
        .with_ansi(false)
        .try_init();
    let var = |k: &str| std::env::var(k).ok();
    let delay = var("OCW_DROP_DELAY_MS").map_or(0, |v| v.parse().unwrap());
    let runs: usize = var("OCW_DROP_RUNS").map_or(20, |v| v.parse().unwrap());
    let lengths = var("OCW_DROPS").unwrap_or("1,2,5,10,20".into());
    let rider = match var("OCW_DROP_RIDER").as_deref() {
        Some("older") => Rider::OlderApp,
        Some("web") => Rider::Web,
        _ => Rider::App,
    };
    let bots: u32 = var("OCW_DROP_BOTS").map_or(0, |v| v.parse().unwrap());
    println!(
        "{rider:?}, {bots} others, one-way delay {delay} ms, {runs} runs per drop length (median / worst s)"
    );
    println!(
        "| Drop s | First snapshot | First fresh snapshot | Oldest snapshot, age | First input | Lost connections |"
    );
    println!("|---|---|---|---|---|---|");
    for drop_s in lengths.split(',').map(|v| v.parse::<f64>().unwrap()) {
        let mut all = Vec::new();
        while all.len() < runs {
            let n = (runs - all.len()).min(5);
            let delay = Duration::from_millis(delay);
            all.extend(drops((rider, bots), n, drop_s, 32.0, delay));
        }
        let col = |f: fn(&Recovery) -> Option<f64>| {
            let mut v: Vec<f64> = all.iter().filter_map(f).collect();
            v.sort_by(f64::total_cmp);
            v.last().map_or("–".into(), |max| {
                format!("{:.2} / {max:.2}", v[v.len() / 2])
            })
        };
        let lost = all
            .iter()
            .filter(|r| matches!(r.status, LinkStatus::Closed(_)))
            .count();
        println!(
            "| {drop_s} | {} | {} | {} | {} | {lost} of {} |",
            col(|r| r.snapshot),
            col(|r| r.fresh),
            col(|r| r.snapshot.map(|_| r.oldest_s)),
            col(|r| r.input),
            all.len()
        );
        for r in all
            .iter()
            .filter(|r| matches!(r.status, LinkStatus::Closed(_)))
        {
            println!("lost after {:.1} s: {:?}", r.ended, r.status);
        }
    }
}

/// The ride goes on within this time after the network is back (spec 6.2
/// *After a drop*: about half a second; the rest is room for a busy
/// machine). Before the fix it took up to the length of the drop.
const RECOVERY_LIMIT_S: f64 = 2.0;

/// The oldest snapshot that comes after a drop is no older than this when
/// it arrives (about half a second; the client takes a state of its own
/// rider more than 2 s old as it is, a jump back).
const OLDEST_LIMIT_S: f64 = 1.0;

/// Four drops of `drop_s`: the connection stays, and both sides hear each
/// other again within the limit. 20 others ride along: their snapshots
/// fill QUIC's window within 2 s, a lone rider's only after 5 s – that is
/// why the test of 5 s alone used to fail now and then.
fn both_sides_recover(rider: Rider, drop_s: f64) {
    let all = drops((rider, 20), 4, drop_s, 15.0, Duration::from_millis(20));
    // What waited comes first: one snapshot of the last probe, not the
    // oldest of a full buffer (1.4 s here, 4 s in a group of six). (The
    // middle of the four: a busy machine may miss a probe.)
    let mut ages: Vec<f64> = all.iter().map(|r| r.oldest_s).collect();
    ages.sort_by(f64::total_cmp);
    assert!(ages[1] <= OLDEST_LIMIT_S, "old snapshots first: {all:?}");
    for r in all {
        // (One may have been on its way, or queued, when the drop began.)
        assert!(r.leaked <= 2, "got through the drop: {r:?}");
        assert!(matches!(r.status, LinkStatus::Connected { .. }), "{r:?}");
        let within = |t: Option<f64>| t.is_some_and(|t| t <= RECOVERY_LIMIT_S);
        assert!(within(r.snapshot) && within(r.fresh), "{r:?}");
        // An older app's own side waits for QUIC's next probe.
        assert!(rider != Rider::App || within(r.input), "{r:?}");
    }
}

/// A few seconds without any packet are ridden out: no disconnect, and
/// the ride goes on at once when the network is back.
#[test]
fn a_drop_of_five_seconds_keeps_the_connection() {
    both_sides_recover(Rider::App, 5.0);
}

/// The longer the drop, the longer QUIC alone waited after it.
#[test]
fn after_a_long_drop_both_sides_hear_each_other_at_once() {
    both_sides_recover(Rider::App, 12.0);
}

/// Apps up to 0.2.16 and browsers hear a new server at once too.
#[test]
fn older_apps_and_browsers_hear_the_server_at_once_after_a_drop() {
    both_sides_recover(Rider::OlderApp, 5.0);
    both_sides_recover(Rider::Web, 5.0);
}

/// After a long drop an app up to 0.2.16 must be heard first: what the
/// server sends before that delays the app's own next probe past the idle
/// timeout (`net::probe`). So the server stops asking after 10 s and
/// answers the app's probe.
#[test]
#[ignore = "takes about 35 s: run with --include-ignored"]
fn an_older_app_rides_on_after_a_long_drop() {
    let runs = drops(
        (Rider::OlderApp, 20),
        8,
        18.0,
        15.0,
        Duration::from_millis(20),
    );
    let on = runs
        .iter()
        .filter(|r| matches!(r.status, LinkStatus::Connected { .. }) && r.input.is_some())
        .count();
    // Not all: the server's own QUIC may still speak first.
    assert!(on >= 4, "{on} of 8 ride on: {runs:#?}");
}

/// 40 s without a packet: both sides time out; the rejoin is a new rider.
#[test]
#[ignore = "takes about 45 s: run with --include-ignored"]
fn a_drop_of_forty_seconds_ends_the_connection_and_the_rejoin_is_new() {
    let server = Server::start();
    let relay = Relay::start(server.addr);
    let c = connect(&relay, &server, "Bea Climber", None);
    let w = welcome(&c, 10);
    let mut seq = 0;
    snapshots(&c, w.rider_id, 1.0, &mut seq);
    relay.set(DROP_ALL);
    let start = Instant::now();
    while !matches!(c.status(), LinkStatus::Closed(_)) {
        assert!(start.elapsed() < Duration::from_secs(40), "no timeout");
        thread::sleep(Duration::from_millis(100));
    }
    let LinkStatus::Closed(reason) = c.status() else {
        unreachable!()
    };
    assert_eq!(reason, "connection timed out");
    let t = start.elapsed().as_secs_f64();
    assert!((25.0..35.0).contains(&t), "timed out after {t:.1} s");
    while start.elapsed() < Duration::from_secs(40) {
        thread::sleep(Duration::from_millis(100));
    }
    relay.set(PASS);
    assert_eq!(server.riders(), 0, "the server dropped the rider too");
    let c2 = connect(&relay, &server, "Bea Climber", Some(w.rejoin_token.clone()));
    let w2 = welcome(&c2, 10);
    assert!(!w2.resumed);
    assert_eq!(w2.display_name, "Bea Climber", "the name is free again");
}

/// The server's packets lost, the client's not: the client gives up after
/// its idle timeout while the server still has the rider – the rejoin
/// takes it over and the server closes the old connection.
#[test]
#[ignore = "takes about 35 s: run with --include-ignored"]
fn a_rejoin_while_the_server_still_has_the_rider_resumes_it() {
    let server = Server::start();
    let relay = Relay::start(server.addr);
    let c = connect(&relay, &server, "Cleo Sprinter", None);
    let w = welcome(&c, 10);
    let mut seq = 0;
    let (_, before) = snapshots(&c, w.rider_id, 3.0, &mut seq);
    relay.set(DROP_DOWN);
    let start = Instant::now();
    while !matches!(c.status(), LinkStatus::Closed(_)) {
        assert!(start.elapsed() < Duration::from_secs(40), "no timeout");
        seq += 1;
        c.send(sample(seq));
        thread::sleep(Duration::from_millis(100));
    }
    relay.set(PASS);
    assert_eq!(server.riders(), 1, "the server still has the rider");
    let c2 = connect(
        &relay,
        &server,
        "Cleo Sprinter",
        Some(w.rejoin_token.clone()),
    );
    let w2 = welcome(&c2, 10);
    assert!(w2.resumed, "taken over");
    assert_eq!(w2.rider_id, w.rider_id);
    let (n, after) = snapshots(&c2, w2.rider_id, 2.0, &mut seq);
    assert!(n >= 5);
    assert!(
        after.unwrap() > before.unwrap(),
        "rode on from where it was: {before:?} -> {after:?}"
    );
    // The old connection was closed at once, not after the server's idle
    // timeout: one rider.
    thread::sleep(Duration::from_millis(500));
    assert_eq!(server.riders(), 1);
}
