//! Network bots on a streamed world's road network (spec 11.4.1, decided
//! 2026-12-18): a game server rides a made-up grid zone in free ride, the
//! bots open the same zone lean (only the graph blocks near the start,
//! the next one as they near it) and ride over the real QUIC transport –
//! no refusal, the server's paths read, exits chosen at the junctions and
//! taken by the server, the prediction within the 6.2.1 thresholds, the
//! bots' world small.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ocw_bot::world::{BOT_MAX_BLOCKS, BotWorld, WorldSource};
use ocw_bot::{BotRider, Pacing, RiderConfig};
use ocw_core::SIM_DT;
use ocw_server::net::tls::parse_fingerprint;
use ocw_server::net::{
    ClientOptions, LinkStatus, NetClient, NetServer, ServerIdentity, ServerTrust,
};
use ocw_server::worlds::{CourseRoute, load_course_as, with_start};
use ocw_server::{GameServer, ServerConfig};
use ocw_world::WorldPackage;
use ocw_world::package::{Tile, TileKey};
use ocw_worldstore::{LoadOptions, WorldCache};

/// A made-up town of streets: rows along x every `ROW_M`, cross streets
/// every `CROSS_M`, 20 km east – west (three 8 km blocks), flat but for a
/// gentle wave.
const LENGTH_M: f64 = 20_000.0;
const CROSS_M: f64 = 150.0;
const ROW_M: f64 = 150.0;
const ROWS: u32 = 3;
const Z0: f64 = 300.0;
const SAMPLES: u32 = 5;
/// The server's start: 5 km east, in the first block (3 km from the
/// second one: a bot's lean open does not load it, its ride asks for it).
const START: (f64, f64) = (5_000.0, Z0 + ROW_M);

fn town() -> WorldPackage {
    use ocw_world::geo::{Projection, UtmFrame, UtmZone};
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
    let mut tiles = std::collections::BTreeMap::new();
    for x in 0..(LENGTH_M / 1000.0) as i32 {
        let key = TileKey { x, z: 0 };
        tiles.insert(
            key,
            Tile {
                key,
                heights: vec![400.0; (SAMPLES * SAMPLES) as usize],
                roads: Vec::new(),
            },
        );
    }
    let cols = (LENGTH_M / CROSS_M) as u32;
    let v = |c: u32, r: u32| VertexId(r * (cols + 1) + c);
    let mut vertices = Vec::new();
    for r in 0..ROWS {
        for c in 0..=cols {
            vertices.push([50.0 + f64::from(c) * CROSS_M, Z0 + f64::from(r) * ROW_M]);
        }
    }
    let mut edges = Vec::new();
    let mut add = |a: VertexId, b: VertexId, class: RoadClass, name: &str| {
        let (pa, pb): ([f64; 2], [f64; 2]) = (vertices[a.0 as usize], vertices[b.0 as usize]);
        let len = (pb[0] - pa[0]).hypot(pb[1] - pa[1]);
        let n = (len / 5.0).ceil() as usize + 1;
        let i = edges.len() as u64;
        edges.push(Edge {
            id: EdgeId(5000 + i),
            from: a,
            to: b,
            points: vec![pa, pb],
            class,
            name: Some(name.into()),
            width_m: 6.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: 100 + i as i64,
            profile: (0..n)
                .map(|k| 400.0 + ((pa[0] + k as f64 * 5.0) / 900.0).sin() * 3.0)
                .collect(),
        });
    };
    for r in 0..ROWS {
        for c in 0..cols {
            add(
                v(c, r),
                v(c + 1, r),
                RoadClass::Secondary,
                "Ada-Rider-Allee",
            );
        }
    }
    for c in 0..=cols {
        for r in 0..ROWS - 1 {
            add(
                v(c, r),
                v(c, r + 1),
                RoadClass::Residential,
                "Bea-Climber-Gasse",
            );
        }
    }
    let graph = RoadGraph {
        vertices,
        edges,
        boundary_vertices: Default::default(),
    };
    let mut pkg = WorldPackage {
        name: "Bot town (made up)".into(),
        origin: (47.2, 9.5),
        tile_size_m: 1000.0,
        samples: SAMPLES,
        tiles,
        graph: Some(Arc::new(graph)),
        landuse: None,
        buildings: None,
        bridges: None,
        routes: Vec::new(),
        region: None,
        time_zone: Some("Europe/Berlin".into()),
        look: Default::default(),
        obstacles: None,
        places: None,
        junctions: None,
        traffic: None,
        aero: None,
        projection: None,
    };
    // On the 8 km lines: blocks 768, 776 and 784 km east.
    pkg.set_projection(Projection::Utm(UtmFrame {
        zone: UtmZone::new(32, false).unwrap(),
        easting0: 768_000.0,
        northing0: 5_232_000.0,
    }));
    WorldPackage::from_bytes(&pkg.to_bytes()).unwrap()
}

fn write_grid(dir: &Path) -> PathBuf {
    let pkg = town();
    let (zone, files) = ocw_world::grid::files::grid_files(&pkg).unwrap();
    let root = dir.join("grid");
    for (path, bytes) in &files {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
    let index = ocw_world::grid::files::GridIndex {
        format: ocw_world::grid::files::INDEX_FORMAT,
        version: "test".into(),
        source: pkg.name.clone(),
        zones: vec![zone],
    };
    std::fs::write(
        root.join(ocw_world::grid::files::INDEX_FILE),
        index.to_json(),
    )
    .unwrap();
    root
}

struct TestServer {
    addr: std::net::SocketAddr,
    fingerprint: String,
    /// The longest its loop fell behind its clock (ms): a busy machine.
    late_ms: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl TestServer {
    /// `ocw-server --listen` on the grid in free ride from [`START`].
    fn start(spec: String, cache: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let late_ms = Arc::new(AtomicU64::new(0));
        let (s, late) = (stop.clone(), late_ms.clone());
        let thread = thread::spawn(move || {
            let opts = LoadOptions {
                allow_unsigned: true,
                ..LoadOptions::new(
                    ocw_world::manifest::TrustStore::default(),
                    WorldCache::new(cache),
                )
            };
            let (course, _, origin) =
                load_course_as(&spec, CourseRoute::Free, &opts, false, 7, true).unwrap();
            let course = with_start(course, START).unwrap();
            let mut game = GameServer::new(
                course,
                ServerConfig {
                    geo_projection: Some(origin),
                    ..Default::default()
                },
            );
            let identity = ServerIdentity::self_signed().unwrap();
            let mut net = NetServer::bind("127.0.0.1:0".parse().unwrap(), &identity).unwrap();
            tx.send((net.local_addr(), net.fingerprint().to_owned()))
                .unwrap();
            let tick = Duration::from_secs_f64(SIM_DT);
            let mut next = Instant::now();
            while !s.load(Ordering::SeqCst) {
                net.pump(&mut game);
                let out = game.tick();
                let directed = game.take_directed();
                net.broadcast(&game, &out);
                net.send_directed(directed, None);
                next += tick;
                match next.checked_duration_since(Instant::now()) {
                    Some(w) => thread::sleep(w),
                    None => {
                        let behind = next.elapsed().as_millis() as u64;
                        late.fetch_max(behind, Ordering::SeqCst);
                    }
                }
            }
            net.shutdown();
        });
        let (addr, fingerprint) = rx.recv_timeout(Duration::from_secs(60)).unwrap();
        Self {
            addr,
            fingerprint,
            late_ms,
            stop,
            thread: Some(thread),
        }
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

fn config(name: &str, k: u32) -> RiderConfig {
    let (bike, look) = ocw_server::bot_bike(k);
    RiderConfig {
        name: name.into(),
        weight_kg: 68.0 + f64::from(k) * 3.0,
        bike,
        look,
        pacing: Pacing {
            base_w: ocw_bot::rider_power_w(230.0, k),
            phase: f64::from(k) * 1.7,
            follow: None,
        },
        restart_after_s: None,
    }
}

/// The decision of 2026-12-18 at the layer the load test uses: bots over
/// QUIC on a free-ride server of a streamed world.
#[test]
fn network_bots_ride_a_streamed_worlds_road_network() {
    let tmp = tempfile::tempdir().unwrap();
    let root = write_grid(tmp.path());
    let spec = root.to_str().unwrap().to_owned();
    let server = TestServer::start(spec.clone(), tmp.path().join("server-cache"));
    let mut world = BotWorld::open(
        &WorldSource::Local {
            spec,
            allow_unsigned: true,
        },
        Some([START.0, START.1]),
    )
    .unwrap();
    let opened = world.stats();
    assert_eq!(opened.zone_blocks, 3, "{opened:?}");
    assert_eq!(opened.blocks, 1, "a lean open: only the start's block");
    let trust = ServerTrust::Pinned(parse_fingerprint(&server.fingerprint).unwrap());
    let names = [
        "load-test-001",
        "load-test-002",
        "load-test-003",
        "load-test-004",
        "load-test-005",
        "load-test-006",
    ];
    let mut bots: Vec<(BotRider, NetClient)> = names
        .iter()
        .enumerate()
        .map(|(k, n)| {
            let mut b =
                BotRider::free_ride(config(n, k as u32), world.network().clone(), 17 + k as u64);
            let net =
                NetClient::connect(server.addr, "localhost", &trust, ClientOptions::default())
                    .unwrap();
            let hello = b.hello();
            b.count_tx(hello.len());
            net.send(hello);
            (b, net)
        })
        .collect();
    let start = Instant::now();
    let tick = Duration::from_secs_f64(SIM_DT);
    let mut next = Instant::now();
    let mut grew = 0;
    let mut next_world = 0.0;
    let mut bots_late_s = 0.0f64;
    let seconds = 35.0;
    loop {
        let now = start.elapsed().as_secs_f64();
        if now >= seconds {
            break;
        }
        if now >= next_world {
            next_world = now + 0.5;
            let places: Vec<[f64; 2]> = bots.iter().filter_map(|(b, _)| b.place()).collect();
            let in_use = bots.iter().flat_map(|(b, _)| b.edges_in_use()).collect();
            if let Some(net) = world.update(now, &places, in_use) {
                grew += 1;
                for (b, _) in &mut bots {
                    assert!(b.grow_network(net.clone()), "the path rides on");
                }
            }
        }
        for (b, net) in &mut bots {
            for m in net.receive() {
                b.count_rx(m.len());
                b.observe_timing(&m, now, 0.0);
                b.on_message(&m, now);
            }
            if let Some(rtt) = net.rtt() {
                b.set_snapshot_age(rtt.as_secs_f64() / 2.0);
            }
            if let LinkStatus::Closed(reason) = net.status() {
                b.close(&reason, now);
            }
            for m in b.tick(now) {
                b.count_tx(m.len());
                net.send(m);
            }
        }
        next += tick;
        match next.checked_duration_since(Instant::now()) {
            Some(w) => thread::sleep(w),
            None => bots_late_s = bots_late_s.max(next.elapsed().as_secs_f64()),
        }
    }
    // While the machine lets the server or the bots stand still, the other
    // side rides on: that far apart is no fault of the prediction. (On
    // 2026-12-22 a stall of 1.26 s under a full test run made 5.00 m.)
    let late_s = bots_late_s + server.late_ms.load(Ordering::SeqCst) as f64 / 1000.0;
    let reports: Vec<_> = bots.iter().map(|(b, _)| b.report()).collect();
    for (_, net) in bots {
        net.close();
    }
    drop(server);
    let mut junctions = 0;
    let mut chosen = 0;
    for r in &reports {
        assert!(r.rejected.is_none() && r.closed.is_none(), "{r:?}");
        assert!(r.free_ride && r.joined_at_s.is_some(), "{r:?}");
        assert!(r.path_updates > 0 && r.path_errors == 0, "{r:?}");
        assert!(r.ridden_m() > 150.0, "rode on: {r:?}");
        assert!(r.samples_acked, "{r:?}");
        assert!(!r.others_seen.is_empty(), "{r:?}");
        // The 6.2.1 thresholds (`ocw-bot verdict`'s defaults): no
        // desync, no visible jump.
        assert!(r.prediction_samples > 50, "{r:?}");
        assert!(
            r.prediction_error_mean_m() <= 0.5
                && r.prediction_error_max_m
                    < ocw_sim::prediction::SNAP_THRESHOLD_M + late_s * r.max_speed_mps,
            "prediction: mean {:.3} m, max {:.2} m, loops up to {late_s:.2} s late: {r:?}",
            r.prediction_error_mean_m(),
            r.prediction_error_max_m
        );
        assert!(
            r.position_jumps == 0 || late_s > 0.3,
            "loops up to {late_s:.2} s late: {r:?}"
        );
        assert!(r.rx_bytes > 10_000 && r.tx_bytes > 1_000, "{r:?}");
        junctions += r.junctions;
        chosen += r.turns_chosen;
    }
    assert!(junctions >= 6, "junctions met: {junctions}");
    assert!(
        chosen >= 1,
        "exits chosen off the default: {chosen} of {junctions}"
    );
    // The world stays small: the blocks near the riders, at most the
    // bot's limit; the next block was asked for and joined.
    let st = world.stats();
    assert!(
        st.blocks <= BOT_MAX_BLOCKS && st.peak_blocks <= BOT_MAX_BLOCKS,
        "{st:?}"
    );
    assert!(
        st.block_loads >= 1 && grew >= 1,
        "the next block came: {st:?}"
    );
    assert_eq!(st.block_failures, 0, "{st:?}");
}

/// A bot with a world on a route server, and one without on a free-ride
/// server: refused with the reason (no ride on the wrong course).
#[test]
fn a_bot_on_a_route_server_is_refused_without_a_world_and_vice_versa() {
    use ocw_protocol::v1::{self, server_message::Msg as S};
    let tmp = tempfile::tempdir().unwrap();
    let root = write_grid(tmp.path());
    let world = BotWorld::open(
        &WorldSource::Local {
            spec: root.to_str().unwrap().into(),
            allow_unsigned: true,
        },
        None,
    )
    .unwrap();
    let welcome = |free_ride: bool| {
        ocw_protocol::encode(&ocw_protocol::server_message(S::Welcome(v1::Welcome {
            protocol_version: ocw_protocol::PROTOCOL_VERSION,
            rider_id: 1,
            route_id: "loop".into(),
            free_ride,
            ..Default::default()
        })))
    };
    // A road-network bot on a route server.
    let mut b = BotRider::free_ride(config("load-test-007", 7), world.network().clone(), 1);
    b.on_message(&welcome(false), 0.0);
    let r = b.report();
    assert!(r.rejected.as_deref().unwrap().contains("course mismatch"));
    // A route bot on a free-ride server: told to give the world.
    let mut b = BotRider::new(config("load-test-008", 8), ocw_world::Route::test_loop());
    b.on_message(&welcome(true), 0.0);
    let r = b.report();
    assert!(
        r.rejected.as_deref().unwrap().contains("--join-info"),
        "{r:?}"
    );
}
