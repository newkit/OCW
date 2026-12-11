//! Rooms end to end on 127.0.0.1 (spec 6.2 *Rooms*): one network server,
//! two games – `main` and `sunday` – and clients that name their room in
//! the Hello; an unknown room is refused and the client may try again.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use ocw_core::SIM_DT;
use ocw_protocol::v1::{self, client_message::Msg as C, server_message::Msg as S};
use ocw_protocol::{PROTOCOL_VERSION, client_message, decode_server, encode};
use ocw_server::net::tls::parse_fingerprint;
use ocw_server::net::{ClientOptions, Games, NetClient, NetServer, ServerIdentity, ServerTrust};
use ocw_server::{GameServer, MAIN_ROOM, ServerConfig};
use ocw_world::Route;

struct Two {
    main: GameServer,
    sunday: GameServer,
}

impl Games for Two {
    fn game(&mut self, room: &str) -> Option<&mut GameServer> {
        match room {
            MAIN_ROOM => Some(&mut self.main),
            "sunday" => Some(&mut self.sunday),
            _ => None,
        }
    }
}

fn hello(name: &str, room: Option<&str>) -> Vec<u8> {
    encode(&client_message(C::Hello(v1::Hello {
        protocol_version: PROTOCOL_VERSION,
        display_name: name.into(),
        profile: Some(ocw_core::RiderProfile::default().into()),
        room: room.map(str::to_owned),
        ..Default::default()
    })))
}

/// The first answer to a hello: `Ok(rider id)` or `Err(reject reason)`.
fn answer(client: &NetClient) -> Result<u32, String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        for bytes in client.receive() {
            match decode_server(&bytes).unwrap() {
                S::Welcome(w) => return Ok(w.rider_id),
                S::Reject(r) => return Err(r.reason),
                _ => {}
            }
        }
        assert!(Instant::now() < deadline, "no answer to the hello");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn each_hello_lands_in_its_room() {
    let (tx, rx) = mpsc::channel();
    let counts = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
    let stop = Arc::new(AtomicBool::new(false));
    let (c, s) = (counts.clone(), stop.clone());
    let server = thread::spawn(move || {
        let identity = ServerIdentity::self_signed().unwrap();
        let mut net = NetServer::bind("127.0.0.1:0".parse().unwrap(), &identity).unwrap();
        tx.send((net.local_addr(), net.fingerprint().to_owned()))
            .unwrap();
        let config = ServerConfig {
            bots: 0,
            ..Default::default()
        };
        let mut games = Two {
            main: GameServer::new(Route::test_loop(), config.clone()),
            sunday: GameServer::new(Route::test_hills(), config),
        };
        games
            .sunday
            .set_connection_base(ocw_server::rooms::connection_base(1));
        while !s.load(Ordering::SeqCst) {
            net.pump(&mut games);
            for g in [&mut games.main, &mut games.sunday] {
                let out = g.tick();
                net.broadcast(g, &out);
                net.send_directed(g.take_directed(), None);
            }
            c[0].store(games.main.connections().count(), Ordering::SeqCst);
            c[1].store(games.sunday.connections().count(), Ordering::SeqCst);
            thread::sleep(Duration::from_secs_f64(SIM_DT));
        }
        // The connection ids of the two rooms never meet.
        assert!(games.main.connections().all(|id| id.0 < 1 << 40));
        assert!(games.sunday.connections().all(|id| id.0 > 1 << 40));
        net.shutdown();
    });
    let (addr, fp) = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let trust = ServerTrust::Pinned(parse_fingerprint(&fp).unwrap());
    let connect =
        || NetClient::connect(addr, "localhost", &trust, ClientOptions::default()).unwrap();

    // No room: `main`, as every older client.
    let ada = connect();
    ada.send(hello("Ada", None));
    assert!(answer(&ada).is_ok());
    // `main` by its name.
    let bea = connect();
    bea.send(hello("Bea", Some("main")));
    assert!(answer(&bea).is_ok());
    // The second room.
    let cem = connect();
    cem.send(hello("Cem", Some("sunday")));
    assert!(answer(&cem).is_ok());
    // A room the server does not run: refused, and the connection stays
    // for another hello.
    let dan = connect();
    dan.send(hello("Dan", Some("gone")));
    let why = answer(&dan).unwrap_err();
    assert!(why.contains("gone"), "{why}");
    dan.send(hello("Dan", Some("sunday")));
    assert!(answer(&dan).is_ok());

    let deadline = Instant::now() + Duration::from_secs(10);
    while (
        counts[0].load(Ordering::SeqCst),
        counts[1].load(Ordering::SeqCst),
    ) != (2, 2)
    {
        assert!(
            Instant::now() < deadline,
            "riders per room: {} and {}",
            counts[0].load(Ordering::SeqCst),
            counts[1].load(Ordering::SeqCst)
        );
        thread::sleep(Duration::from_millis(10));
    }
    // Names are per room: Ada may ride in `sunday` too.
    let ada2 = connect();
    ada2.send(hello("Ada", Some("sunday")));
    assert!(answer(&ada2).is_ok());

    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}
