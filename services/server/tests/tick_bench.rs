//! The server's tick and snapshot broadcast (realism plan T4b): the
//! `GameServer::tick` of a free ride on a road grid with junctions, with
//! N riders as bots and one compact client, and as N compact clients; µs
//! per tick without and with the broadcast (`compact_snapshots`, every 5th
//! tick), per rider and per connection.
//!
//! `cargo test` runs the small smoke test; the numbers are `make
//! bench-tick` (`cargo test --release -p ocw-server --test tick_bench --
//! --ignored --nocapture`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use ocw_protocol::v1::{self, client_message::Msg as C, server_message::Msg as S};
use ocw_protocol::{PROTOCOL_VERSION, client_message, decode_server, encode};
use ocw_server::{ConnectionId, Course, GameServer, ServerConfig};
use ocw_sim::FreeRideStart;
use ocw_world::RoadNetwork;
use ocw_world::bench_kit::{grid, median_p95, report_line};

/// The server ticks per snapshot broadcast (10 Hz).
const BROADCAST: u64 = 5;

struct Bench {
    server: GameServer,
    conns: Vec<ConnectionId>,
    ticks: u64,
    seq: u32,
    path_updates: u64,
}

/// What one tick gave out.
struct Tick {
    us: f64,
    broadcast: bool,
    /// Bytes to send, over all connections.
    bytes: usize,
}

impl Bench {
    /// `bots` server riders and `conns` compact clients on the grid, every
    /// seed and instant fixed.
    fn new(bots: u32, conns: u32) -> Self {
        let net = Arc::new(RoadNetwork::new(grid(24, 200.0)).with_package_name("Bench grid"));
        let config = ServerConfig {
            bots,
            collisions: true,
            real_epoch_ms: Some(1_750_000_000_000),
            weather_seed: Some(7),
            air_seed: Some(11),
            ..Default::default()
        };
        let course = Course::FreeRide {
            net: net.clone(),
            start: FreeRideStart {
                edge: net.graph().edges.len() / 2,
                offset_m: 10.0,
                forward: true,
            },
        };
        let mut server = GameServer::new(course, config);
        let world = ocw_protocol::world_id(&net);
        let conns = (0..conns)
            .map(|i| {
                let conn = server.connect();
                let hello = encode(&client_message(C::Hello(v1::Hello {
                    protocol_version: PROTOCOL_VERSION,
                    display_name: format!("Ada Rider {}", i + 1),
                    world: Some(world.clone()),
                    rider_weight_kg: Some(55.0 + (i % 40) as f32),
                    compact_snapshots: true,
                    route_tracks: true,
                    takes_route_edges: true,
                    weather_cells: true,
                    rides_earth: true,
                    ..Default::default()
                })));
                let replies = server.handle(conn, &hello);
                assert!(
                    replies
                        .iter()
                        .any(|r| matches!(decode_server(r), Ok(S::Welcome(_)))),
                    "rider {i} was not welcomed"
                );
                conn
            })
            .collect();
        Self {
            server,
            conns,
            ticks: 0,
            seq: 0,
            path_updates: 0,
        }
    }

    fn tick(&mut self) -> Tick {
        // Every client's samples at 10 Hz, spread over the ticks.
        let phase = self.ticks % BROADCAST;
        if phase == 0 {
            self.seq += 1;
        }
        for (i, conn) in self.conns.iter().enumerate() {
            if i as u64 % BROADCAST == phase {
                let sample = encode(&client_message(C::Sample(v1::SensorSample {
                    seq: self.seq,
                    client_time_us: self.ticks * 20_000,
                    power_w: Some(120.0 + (i % 23) as f32 * 10.0),
                    cadence_rpm: Some(80.0),
                    ..Default::default()
                })));
                self.server.handle(*conn, &sample);
            }
        }
        let start = Instant::now();
        let out = self.server.tick();
        let us = start.elapsed().as_secs_f64() * 1e6;
        self.ticks += 1;
        let directed = self.server.take_directed();
        // What is in `out` goes to every connection.
        let bytes = out.iter().map(Vec::len).sum::<usize>() * self.conns.len()
            + directed.iter().map(|(_, b)| b.len()).sum::<usize>();
        self.path_updates += out
            .iter()
            .filter(|b| matches!(decode_server(b), Ok(S::Path(_))))
            .count() as u64;
        Tick {
            us,
            broadcast: self.ticks.is_multiple_of(BROADCAST),
            bytes,
        }
    }

    /// `warmup` ticks, then up to `ticks` measured ones (at least 100; no
    /// more after `budget`), as report lines.
    fn run(
        &mut self,
        riders: u32,
        case: &str,
        warmup: u64,
        ticks: u64,
        budget: Duration,
    ) -> Vec<String> {
        for _ in 0..warmup {
            self.tick();
        }
        let (mut plain, mut cast, mut all, mut bytes) = (vec![], vec![], vec![], vec![]);
        let start = Instant::now();
        for k in 0..ticks {
            if k >= 100 && k.is_multiple_of(BROADCAST) && start.elapsed() > budget {
                break;
            }
            let t = self.tick();
            all.push(t.us);
            if t.broadcast {
                cast.push(t.us);
                bytes.push(t.bytes as f64);
            } else {
                plain.push(t.us);
            }
        }
        let n = self.conns.len() as u32;
        let conns = f64::from(n.max(1));
        let (plain_med, _) = median_p95(&plain);
        let (cast_med, _) = median_p95(&cast);
        let (bytes_med, _) = median_p95(&bytes);
        let mean = all.iter().sum::<f64>() / all.len().max(1) as f64;
        vec![
            report_line("server", &format!("{case}/tick"), riders, n, &plain, &[]),
            report_line(
                "server",
                &format!("{case}/broadcast-tick"),
                riders,
                n,
                &cast,
                &[
                    ("per_connection_us", (cast_med - plain_med).max(0.0) / conns),
                    ("bytes_per_connection", bytes_med / conns),
                ],
            ),
            report_line(
                "server",
                &format!("{case}/all-ticks"),
                riders,
                n,
                &all,
                &[("mean_us", mean)],
            ),
        ]
    }
}

#[test]
fn smoke() {
    let mut b = Bench::new(4, 2);
    let lines = b.run(6, "smoke", 25, 100, Duration::from_secs(60));
    assert_eq!(lines.len(), 3);
    assert!(lines[1].contains("\"samples\":20,"), "{}", lines[1]);
    assert_eq!(b.server.session().rider_count(), 6);
    assert!(
        b.server
            .session()
            .snapshot()
            .iter()
            .all(|r| r.state.distance > 1.0),
        "every rider rides"
    );
}

#[test]
#[ignore = "a bench: make bench-tick"]
fn bench() {
    // Other numbers of riders: `BENCH_RIDERS=800,1200` (where does a
    // broadcast tick reach the 20 ms of a tick?).
    let riders: Vec<u32> = std::env::var("BENCH_RIDERS").map_or(vec![50, 200, 500], |v| {
        v.split(',')
            .map(|n| n.trim().parse().expect("BENCH_RIDERS: numbers"))
            .collect()
    });
    for riders in riders {
        // Bots and one client (the local server's shape): a minute of
        // riding first, so the paths are through their junctions.
        let mut b = Bench::new(riders - 1, 1);
        for line in b.run(riders, "bots", 3000, 2000, Duration::from_secs(30)) {
            println!("{line}");
        }
        assert!(b.path_updates > 0, "the ride passed junctions");
        // Clients, each sending samples and taking snapshots.
        let mut b = Bench::new(0, riders);
        for line in b.run(riders, "connections", 750, 1500, Duration::from_secs(30)) {
            println!("{line}");
        }
    }
}
