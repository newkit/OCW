//! The server keeps accepting new riders (spec 6.2 *Rejoin*, the
//! public server that stopped answering new handshakes on 2026-11-29 while its
//! riders rode on): one rider rides all along while many others join and
//! leave, are refused, give up mid-handshake, open a connection and never
//! say hello, vanish after their hello (no close: their packets just stop),
//! check the server (`net check`) or join over WebTransport – and after all
//! of it a new rider still gets its `Welcome` at once, over QUIC and over
//! WebTransport.

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use ocw_protocol::v1::client_message::Msg as C;
use ocw_protocol::v1::server_message::Msg as S;
use ocw_protocol::v1::{self};
use ocw_protocol::{PROTOCOL_VERSION, client_message, decode_server, encode};
use ocw_server::net::{
    ClientOptions, LinkStatus, NetClient, NetServer, ServerIdentity, ServerTrust, WebIdentity,
};
use ocw_server::{GameServer, ServerConfig};
use ocw_world::Route;

fn unix_now_s() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

struct Server {
    quic: SocketAddr,
    web: SocketAddr,
    fp: String,
    web_hash: String,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Server {
    fn start() -> Self {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let thread = thread::spawn(move || {
            let id = ServerIdentity::self_signed().unwrap();
            let mut net = NetServer::bind("127.0.0.1:0".parse().unwrap(), &id).unwrap();
            let web = net
                .listen_webtransport(
                    "127.0.0.1:0".parse().unwrap(),
                    WebIdentity::generate(unix_now_s()).unwrap(),
                    None,
                )
                .unwrap();
            tx.send((
                net.local_addr(),
                web,
                net.fingerprint().to_owned(),
                net.web_cert_hash().unwrap(),
            ))
            .unwrap();
            let mut game = GameServer::new(Route::test_loop(), ServerConfig::default());
            while !s.load(Ordering::SeqCst) {
                net.pump(&mut game);
                let out = game.tick();
                net.broadcast(&game, &out);
                thread::sleep(Duration::from_millis(20));
            }
            net.shutdown();
        });
        let (quic, web, fp, web_hash) = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        Self {
            quic,
            web,
            fp,
            web_hash,
            stop,
            thread: Some(thread),
        }
    }

    fn trust(&self) -> ServerTrust {
        ServerTrust::Pinned(ocw_server::net::tls::parse_fingerprint(&self.fp).unwrap())
    }

    fn quic(&self) -> NetClient {
        NetClient::connect(
            self.quic,
            "localhost",
            &self.trust(),
            ClientOptions::default(),
        )
        .unwrap()
    }

    fn web(&self) -> NetClient {
        let trust =
            ServerTrust::Pinned(ocw_server::net::tls::parse_fingerprint(&self.web_hash).unwrap());
        NetClient::connect_web(
            &format!("https://{}", self.web),
            &trust,
            ClientOptions::default(),
        )
        .unwrap()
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

fn hello(name: &str, version: u32) -> Vec<u8> {
    encode(&client_message(C::Hello(v1::Hello {
        protocol_version: version,
        display_name: name.into(),
        ..Default::default()
    })))
}

fn sample(seq: u32) -> Vec<u8> {
    encode(&client_message(C::Sample(v1::SensorSample {
        seq,
        power_w: Some(220.0),
        ..Default::default()
    })))
}

/// The first answer to the hello (Welcome or Reject) within `secs`.
fn answer(c: &NetClient, secs: f64) -> Option<S> {
    let start = Instant::now();
    while start.elapsed().as_secs_f64() < secs {
        for m in c.receive() {
            if let Ok(m @ (S::Welcome(_) | S::Reject(_))) = decode_server(&m) {
                return Some(m);
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    None
}

fn connected(c: &NetClient, secs: f64) -> bool {
    let start = Instant::now();
    while start.elapsed().as_secs_f64() < secs {
        if matches!(c.status(), LinkStatus::Connected { .. }) {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    false
}

/// A client whose packets stop after its hello (no close): a relay in
/// front of the server that is torn down, as a rider's network that died.
fn vanishing(server: &Server, name: &str) {
    let front = UdpSocket::bind("127.0.0.1:0").unwrap();
    let back = UdpSocket::bind("127.0.0.1:0").unwrap();
    front
        .set_read_timeout(Some(Duration::from_millis(2)))
        .unwrap();
    back.set_nonblocking(true).unwrap();
    let addr = front.local_addr().unwrap();
    let target = server.quic;
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    let relay = thread::spawn(move || {
        let mut client = None;
        let mut buf = vec![0u8; 65536];
        while !s.load(Ordering::SeqCst) {
            if let Ok((n, from)) = front.recv_from(&mut buf) {
                client = Some(from);
                let _ = back.send_to(&buf[..n], target);
            }
            while let Ok((n, _)) = back.recv_from(&mut buf) {
                if let Some(c) = client {
                    let _ = front.send_to(&buf[..n], c);
                }
            }
        }
    });
    let c =
        NetClient::connect(addr, "localhost", &server.trust(), ClientOptions::default()).unwrap();
    c.send(hello(name, PROTOCOL_VERSION));
    let _ = answer(&c, 3.0);
    // The network dies: nothing more reaches the server, not even a close.
    stop.store(true, Ordering::SeqCst);
    relay.join().unwrap();
    drop(c);
}

#[test]
fn new_riders_keep_being_accepted_after_joins_refusals_and_aborted_handshakes() {
    let server = Server::start();
    // The rider who rides all along.
    let long = server.quic();
    long.send(hello("Dora Longway", PROTOCOL_VERSION));
    assert!(matches!(answer(&long, 5.0), Some(S::Welcome(_))));
    let mut seq = 0;
    let mut ride = |c: &NetClient| {
        seq += 1;
        c.send(sample(seq));
        let _ = c.receive();
    };
    for round in 0..12 {
        // A join and a normal leave.
        let c = server.quic();
        c.send(hello(&format!("Eve Joiner {round}"), PROTOCOL_VERSION));
        assert!(
            matches!(answer(&c, 5.0), Some(S::Welcome(_))),
            "round {round}: join"
        );
        c.close();
        ride(&long);
        // Refused (an old client): the server answers, the client goes.
        let c = server.quic();
        c.send(hello("Fay Oldversion", PROTOCOL_VERSION + 7));
        assert!(
            matches!(answer(&c, 5.0), Some(S::Reject(_))),
            "round {round}: refusal"
        );
        drop(c);
        // A Welcome the client does not want (another course, as `ocw-bot`
        // refuses a world ride): it closes right after it.
        let c = server.quic();
        c.send(hello(&format!("Gil Wrongcourse {round}"), PROTOCOL_VERSION));
        assert!(matches!(answer(&c, 5.0), Some(S::Welcome(_))));
        drop(c);
        // Given up during the handshake.
        drop(server.quic());
        // A handshake and no hello (the server waits for the stream).
        let c = server.quic();
        assert!(connected(&c, 5.0));
        drop(c);
        // A connection check.
        let c = server.quic();
        assert!(connected(&c, 5.0));
        c.close_check();
        // Gone after the hello without a close.
        vanishing(&server, &format!("Hal Vanished {round}"));
        // Over WebTransport too.
        let c = server.web();
        c.send(hello(&format!("Ida Browser {round}"), PROTOCOL_VERSION));
        assert!(
            matches!(answer(&c, 5.0), Some(S::Welcome(_))),
            "round {round}: WebTransport"
        );
        drop(c);
        drop(server.web());
        // Some noise on the port: short and garbage datagrams.
        let noise = UdpSocket::bind("127.0.0.1:0").unwrap();
        let _ = noise.send_to(&[0u8; 40], server.quic);
        let _ = noise.send_to(&[0xc3; 1200], server.quic);
        ride(&long);
    }
    // After all of it: a new rider is answered at once, on both endpoints.
    let t = Instant::now();
    let c = server.quic();
    c.send(hello("Jo Newcomer", PROTOCOL_VERSION));
    assert!(
        matches!(answer(&c, 3.0), Some(S::Welcome(_))),
        "a new QUIC join after the rounds"
    );
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    let w = server.web();
    w.send(hello("Kim Newbrowser", PROTOCOL_VERSION));
    assert!(
        matches!(answer(&w, 3.0), Some(S::Welcome(_))),
        "a new WebTransport join after the rounds"
    );
    // The long rider still rides.
    assert!(matches!(long.status(), LinkStatus::Connected { .. }));
}

/// The server's self-check (its health report): a handshake with itself,
/// closed as a connection check.
#[test]
fn the_server_answers_its_own_self_check() {
    let id = ServerIdentity::self_signed().unwrap();
    let net = NetServer::bind("127.0.0.1:0".parse().unwrap(), &id).unwrap();
    let t = net.self_check_now().expect("answered");
    assert!(t < Duration::from_secs(2), "{t:?}");
    // Bound to every address: it checks over loopback.
    let any = NetServer::bind("0.0.0.0:0".parse().unwrap(), &id).unwrap();
    assert!(any.self_check_now().is_ok());
}
