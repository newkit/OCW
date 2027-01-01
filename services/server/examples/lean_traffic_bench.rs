//! What the road traffic costs a game server on a lean grid world with
//! its riders spread over it (spec 4.7.5 *Road traffic on a lean
//! network*):
//!
//! ```text
//! cargo run --release -p ocw-server --example lean_traffic_bench -- \
//!     GRID_SPEC X,Z RIDERS [SPREAD_KM] [SECONDS]
//! ```
//!
//! The server opens only the blocks around `X,Z`; RIDERS connected riders
//! are set on roads within SPREAD_KM of it (more land comes for them) and
//! ride at 200 W. It prints the tick with the road traffic off and busy
//! (mean, 99th percentile, longest), the vehicles, the cost of the blocks
//! that came and the bytes a rider gets a second.

use std::time::Instant;

use ocw_core::traffic::RoadTraffic;
use ocw_protocol::v1::{self, client_message::Msg as C};
use ocw_protocol::{client_message, encode};
use ocw_server::worlds::{CourseRoute, StartPlace, load_course_from};
use ocw_server::{Course, GameServer, ServerConfig};
use ocw_worldstore::{LoadOptions, WorldCache};

/// The CPU time of this thread so far (s; Linux, else 0): a busy build
/// machine's other jobs are not in it.
fn cpu_s() -> f64 {
    std::fs::read_to_string("/proc/thread-self/schedstat")
        .ok()
        .and_then(|s| s.split(' ').next()?.parse::<f64>().ok())
        .map_or(0.0, |ns| ns * 1e-9)
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let spec = a.first().expect("GRID_SPEC");
    let at: Vec<f64> = a[1].split(',').map(|v| v.parse().expect("X,Z")).collect();
    let riders: usize = a[2].parse().expect("RIDERS");
    let spread: f64 = a.get(3).map_or(10.0, |v| v.parse().expect("km")) * 1000.0;
    let seconds: u32 = a.get(4).map_or(120, |v| v.parse().expect("s"));
    for level in [RoadTraffic::Off, RoadTraffic::Busy] {
        run(spec, [at[0], at[1]], riders, spread, seconds, level);
    }
}

fn run(spec: &str, at: [f64; 2], riders: usize, spread: f64, seconds: u32, level: RoadTraffic) {
    let opts = LoadOptions {
        allow_unsigned: true,
        ..LoadOptions::new(
            Default::default(),
            WorldCache::new(std::env::temp_dir().join("ocw-lean-traffic-bench")),
        )
    };
    let (course, _, origin) = load_course_from(
        spec,
        CourseRoute::Free,
        &opts,
        false,
        1,
        true,
        Some(StartPlace::Local(at[0], at[1])),
    )
    .expect("a grid world");
    assert!(matches!(course, Course::FreeRide { .. }));
    let mut s = GameServer::new(
        course,
        ServerConfig {
            bots: 0,
            voice: None,
            road_traffic: level,
            // Wednesday 10 June 2026, 17:30.
            real_epoch_ms: Some(1_781_105_400_000),
            geo_projection: Some(origin),
            ..Default::default()
        },
    );
    let conns: Vec<_> = (0..riders)
        .map(|i| {
            let conn = s.connect();
            let _ = s.handle(
                conn,
                &encode(&client_message(C::Hello(v1::Hello {
                    protocol_version: ocw_protocol::PROTOCOL_VERSION,
                    display_name: format!("Ada {i}"),
                    profile: Some(ocw_core::RiderProfile::default().into()),
                    compact_snapshots: true,
                    traffic_edge_ids: true,
                    wild_positions: false,
                    roundabout_exit: 0,
                    start_at: None,
                    ..Default::default()
                }))),
            );
            conn
        })
        .collect();
    let ids: Vec<_> = s.session().motions().map(|m| m.0).collect();
    // Evenly over the disc (the golden angle).
    for (i, id) in ids.iter().enumerate() {
        let r = spread * ((i as f64 + 0.5) / riders as f64).sqrt();
        let w = i as f64 * 2.399_963;
        s.session_mut_for_tests()
            .teleport_to(*id, at[0] + r * w.cos(), at[1] + r * w.sin());
    }
    let mut ms = Vec::new();
    let mut bytes = 0usize;
    // Half a minute for the land and the first cars, then measured.
    let warm = 30 * 50;
    let mut cpu = 0.0;
    for k in 0..warm + seconds * 50 {
        if k % 13 == 0 {
            for (i, c) in conns.iter().enumerate() {
                let sample = encode(&client_message(C::Sample(v1::SensorSample {
                    seq: k + 1,
                    power_w: Some(150.0 + (i % 10) as f32 * 15.0),
                    cadence_rpm: Some(85.0),
                    ..Default::default()
                })));
                let _ = s.handle(*c, &sample);
            }
        }
        if k == warm {
            cpu = cpu_s();
        }
        let t = Instant::now();
        let _ = s.tick();
        let d = t.elapsed().as_secs_f64() * 1000.0;
        for (_, b) in s.take_directed() {
            if k >= warm
                && let Ok(v1::server_message::Msg::Traffic(_)) = ocw_protocol::decode_server(&b)
            {
                bytes += b.len();
            }
        }
        if k >= warm {
            ms.push(d);
        } else {
            // The reader thread gets a real second's share.
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
    }
    let cpu = (cpu_s() - cpu) * 1000.0 / ms.len() as f64;
    ms.sort_by(f64::total_cmp);
    let mean = ms.iter().sum::<f64>() / ms.len() as f64;
    let (grown, longest) = s.traffic_grown();
    let (own, own_max) = s.traffic_cost();
    println!(
        "{level:?}: {riders} riders within {:.0} km: {cpu:.3} ms of CPU a tick; tick mean {mean:.3} ms, p99 {:.3} ms, longest {:.3} ms; the traffic's own part mean {own:.3} ms, longest {own_max:.2} ms; {} vehicles; the traffic took {grown} networks, the longest {longest:.2} ms; {:.0} B/s of traffic a rider",
        spread / 1000.0,
        ms[ms.len() * 99 / 100],
        ms[ms.len() - 1],
        s.traffic_sim().map_or(0, |t| t.len()),
        bytes as f64 / riders as f64 / f64::from(seconds),
    );
    if let Some(l) = s
        .session()
        .network()
        .and_then(|n| n.tile_feed().and_then(|f| f.status_line()))
    {
        println!("  {l}");
    }
}
