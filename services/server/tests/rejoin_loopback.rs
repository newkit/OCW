//! Network drops between a QUIC client and a game server over loopback,
//! through a UDP relay that can black-hole the packets (spec 6.2
//! *Rejoin*, 11.4):
//!
//! - a drop of 5 s is ridden out: the connection stays up (idle timeout
//!   30 s, keep-alive 2 s) and the snapshots come again;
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

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use ocw_protocol::v1::client_message::Msg as C;
use ocw_protocol::v1::server_message::Msg as S;
use ocw_protocol::v1::{self};
use ocw_protocol::{PROTOCOL_VERSION, client_message, decode_server, encode};
use ocw_server::net::{
    ClientOptions, LinkStatus, NetClient, NetServer, ServerIdentity, ServerTrust,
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
            let mut buf = vec![0u8; 65536];
            while !s.load(Ordering::SeqCst) {
                if let Ok((n, from)) = front.recv_from(&mut buf) {
                    if !flows.iter().any(|(c, _)| *c == from) {
                        let back = UdpSocket::bind("127.0.0.1:0").unwrap();
                        back.set_nonblocking(true).unwrap();
                        flows.push((from, back));
                    }
                    let (_, back) = flows.iter().find(|(c, _)| *c == from).unwrap();
                    if m.load(Ordering::SeqCst) != DROP_ALL {
                        let _ = back.send_to(&buf[..n], server);
                    }
                }
                for (client, back) in &flows {
                    while let Ok((n, _)) = back.recv_from(&mut buf) {
                        if m.load(Ordering::SeqCst) == PASS {
                            let _ = front.send_to(&buf[..n], client);
                        }
                    }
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
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Server {
    fn start() -> Self {
        let id = ServerIdentity::self_signed().unwrap();
        let mut net = NetServer::bind("127.0.0.1:0".parse().unwrap(), &id).unwrap();
        let addr = net.local_addr();
        let fingerprint = net.fingerprint().to_owned();
        let riders = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (r, s) = (riders.clone(), stop.clone());
        let thread = thread::spawn(move || {
            let mut game = GameServer::new(Route::test_loop(), ServerConfig::default());
            while !s.load(Ordering::SeqCst) {
                net.pump(&mut game);
                let out = game.tick();
                net.broadcast(&game, &out);
                r.store(game.session().rider_count(), Ordering::SeqCst);
                thread::sleep(Duration::from_millis(20));
            }
            net.shutdown();
        });
        Self {
            addr,
            fingerprint,
            riders,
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

/// A client through the relay that said hello.
fn connect(relay: &Relay, server: &Server, name: &str, token: Option<String>) -> NetClient {
    let trust =
        ServerTrust::Pinned(ocw_server::net::tls::parse_fingerprint(&server.fingerprint).unwrap());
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

/// A few seconds without any packet are ridden out: no disconnect.
#[test]
fn a_drop_of_five_seconds_keeps_the_connection() {
    let server = Server::start();
    let relay = Relay::start(server.addr);
    let c = connect(&relay, &server, "Ada Rider", None);
    let w = welcome(&c, 10);
    let mut seq = 0;
    let (n, _) = snapshots(&c, w.rider_id, 1.0, &mut seq);
    assert!(n >= 5, "{n} snapshots before the drop");
    relay.set(DROP_ALL);
    let (n, _) = snapshots(&c, w.rider_id, 5.0, &mut seq);
    // (One may have been on its way, or queued, when the drop began.)
    assert!(n <= 2, "{n} snapshots got through the drop");
    assert!(
        matches!(c.status(), LinkStatus::Connected { .. }),
        "{:?}",
        c.status()
    );
    relay.set(PASS);
    let (n, d) = snapshots(&c, w.rider_id, 3.0, &mut seq);
    assert!(n >= 10, "{n} snapshots after the drop");
    assert!(d.is_some_and(|d| d > 0));
    assert!(
        matches!(c.status(), LinkStatus::Connected { .. }),
        "{:?}",
        c.status()
    );
    assert_eq!(server.riders(), 1);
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
