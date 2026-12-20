//! Silent riders over the real network path on 127.0.0.1 (spec 6.2
//! *Silent riders*; the ghost riders of 2026-12-20: an iPhone page crashed
//! in a ride and its rider stayed in the room for 8 minutes, because the
//! browser kept the dead page's WebTransport session alive with QUIC
//! keep-alives).
//!
//! A server thread runs the game loop with both endpoints and a short
//! silence timeout; the clients are `NetClient`s, whose QUIC connections
//! keep themselves alive (keep-alive 2 s, idle timeout 30 s) whatever the
//! application sends:
//!
//! - a client that said hello and then sends nothing – no samples, no
//!   heartbeat, as a dead page whose browser holds the session – is
//!   dropped after the timeout, over WebTransport and native QUIC, and its
//!   connection is closed with the reason;
//! - a client that keeps sending samples stays, and so does one that sends
//!   only its heartbeats (a page in a background tab, a desktop app whose
//!   frames stall).

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ocw_core::SIM_DT;
use ocw_protocol::v1::{self, client_message::Msg as C, server_message::Msg as S};
use ocw_protocol::{PROTOCOL_VERSION, client_message, decode_server, encode};
use ocw_server::net::tls::parse_fingerprint;
use ocw_server::net::{
    ClientOptions, LinkStatus, NetClient, NetServer, ServerIdentity, ServerTrust, Transport,
    WebIdentity,
};
use ocw_server::{GameServer, ServerConfig};
use ocw_world::Route;

/// The test server's silence timeout (the default is 30 s).
const SILENCE: Duration = Duration::from_secs(2);

struct TestServer {
    quic: SocketAddr,
    web: SocketAddr,
    fingerprint: String,
    web_hash: String,
    riders: Arc<AtomicUsize>,
    silent: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl TestServer {
    fn start() -> Self {
        let (tx, rx) = mpsc::channel();
        let riders = Arc::new(AtomicUsize::new(0));
        let silent = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (r, q, s) = (riders.clone(), silent.clone(), stop.clone());
        let thread = thread::spawn(move || {
            let identity = ServerIdentity::self_signed().unwrap();
            let mut net = NetServer::bind("127.0.0.1:0".parse().unwrap(), &identity).unwrap();
            net.set_silence_timeout(Some(SILENCE));
            let web = WebIdentity::generate(ocw_server::unix_now_ms() / 1000).unwrap();
            let web_addr = net
                .listen_webtransport("127.0.0.1:0".parse().unwrap(), web, None)
                .unwrap();
            tx.send((
                net.local_addr(),
                web_addr,
                net.fingerprint().to_owned(),
                net.web_cert_hash().unwrap(),
            ))
            .unwrap();
            let mut game = GameServer::new(Route::test_loop(), ServerConfig::default());
            while !s.load(Ordering::SeqCst) {
                net.pump(&mut game);
                let out = game.tick();
                net.broadcast(&game, &out);
                r.store(game.session().rider_count(), Ordering::SeqCst);
                q.store(
                    net.counters(Transport::Quic).silent
                        + net.counters(Transport::WebTransport).silent,
                    Ordering::SeqCst,
                );
                thread::sleep(Duration::from_secs_f64(SIM_DT));
            }
            net.shutdown();
        });
        let (quic, web, fingerprint, web_hash) = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        Self {
            quic,
            web,
            fingerprint,
            web_hash,
            riders,
            silent,
            stop,
            thread: Some(thread),
        }
    }

    fn client(&self, web: bool, heartbeat: Option<Duration>) -> NetClient {
        let options = ClientOptions {
            heartbeat,
            ..Default::default()
        };
        if web {
            let trust = ServerTrust::Pinned(parse_fingerprint(&self.web_hash).unwrap());
            let url = format!("https://127.0.0.1:{}", self.web.port());
            NetClient::connect_web(&url, &trust, options).unwrap()
        } else {
            let trust = ServerTrust::Pinned(parse_fingerprint(&self.fingerprint).unwrap());
            NetClient::connect(self.quic, "localhost", &trust, options).unwrap()
        }
    }

    fn riders(&self) -> usize {
        self.riders.load(Ordering::SeqCst)
    }

    fn silent(&self) -> u64 {
        self.silent.load(Ordering::SeqCst)
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn hello(name: &str) -> Vec<u8> {
    encode(&client_message(C::Hello(v1::Hello {
        protocol_version: PROTOCOL_VERSION,
        display_name: name.into(),
        ..Default::default()
    })))
}

fn sample(seq: u32) -> Vec<u8> {
    encode(&client_message(C::Sample(v1::SensorSample {
        seq,
        power_w: Some(200.0),
        ..Default::default()
    })))
}

/// Says hello and waits for the Welcome.
fn join(c: &NetClient, name: &str) {
    c.send(hello(name));
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        for m in c.receive() {
            if let Ok(S::Welcome(_)) = decode_server(&m) {
                return;
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("no welcome: {:?}", c.status());
}

/// Waits until `f` holds (true) or `secs` passed (false).
fn wait_for(secs: f64, mut f: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed().as_secs_f64() < secs {
        if f() {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    f()
}

/// A client that stops sending while its transport lives on is dropped
/// after the silence timeout, not before, and is told why.
fn a_silent_client_is_dropped(web: bool) {
    let server = TestServer::start();
    let c = server.client(web, None);
    join(&c, "Ada Rider");
    // Rides a moment, then the page "dies": nothing more is sent.
    for seq in 1..=10 {
        c.send(sample(seq));
        thread::sleep(Duration::from_millis(50));
    }
    let quiet = Instant::now();
    assert!(wait_for(2.0, || server.riders() == 1), "the rider joined");
    // Well inside the timeout: still there, the transport alive.
    thread::sleep(SILENCE / 2);
    assert_eq!(server.riders(), 1, "dropped before the timeout");
    assert!(
        matches!(c.status(), LinkStatus::Connected { .. }),
        "{:?}",
        c.status()
    );
    assert!(
        wait_for(SILENCE.as_secs_f64() + 3.0, || server.riders() == 0),
        "the silent rider stayed"
    );
    let after = quiet.elapsed();
    assert!(
        after >= SILENCE - Duration::from_millis(100),
        "dropped after {after:?}"
    );
    assert_eq!(server.silent(), 1);
    // The connection is closed – long before the QUIC idle timeout
    // (30 s), which the keep-alives would never reach anyway.
    assert!(
        wait_for(3.0, || matches!(c.status(), LinkStatus::Closed(_))),
        "{:?}",
        c.status()
    );
    let LinkStatus::Closed(reason) = c.status() else {
        unreachable!()
    };
    assert!(reason.contains("no messages for 2 s"), "{reason}");
}

#[test]
fn a_silent_webtransport_client_is_dropped_whatever_its_keep_alives_do() {
    a_silent_client_is_dropped(true);
}

#[test]
fn a_silent_quic_client_is_dropped_whatever_its_keep_alives_do() {
    a_silent_client_is_dropped(false);
}

/// Riders that keep talking stay: one sends samples, one only its
/// heartbeats (a page in a background tab), one a QUIC desktop whose
/// frames stalled (heartbeats from its network thread; here every 0.5 s
/// for the short timeout, by default every 5 s for 30 s).
#[test]
fn clients_that_keep_talking_stay() {
    let server = TestServer::start();
    let riding = server.client(true, None);
    join(&riding, "Bea Climber");
    let hidden = server.client(true, Some(Duration::from_millis(500)));
    join(&hidden, "Cleo Sprinter");
    let stalled = server.client(false, Some(Duration::from_millis(500)));
    join(&stalled, "Dora Descender");
    assert!(wait_for(2.0, || server.riders() == 3), "all joined");
    let start = Instant::now();
    let mut seq = 0;
    // Three timeouts long.
    while start.elapsed() < SILENCE * 3 {
        seq += 1;
        riding.send(sample(seq));
        thread::sleep(Duration::from_millis(100));
        assert_eq!(server.riders(), 3, "a talking rider was dropped");
    }
    assert_eq!(server.silent(), 0);
    for c in [&riding, &hidden, &stalled] {
        assert!(
            matches!(c.status(), LinkStatus::Connected { .. }),
            "{:?}",
            c.status()
        );
    }
}
