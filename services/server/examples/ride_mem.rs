//! Diagnostic (spec 11.5 *Memory*): the game server's RSS minute by minute
//! over a long simulated ride (as fast as it runs) with 10 bots (Echo riders
//! allowed) and CLIENTS riders at 500 W, with the server binary's allocator.
//! The network makes each road's geometry and junction surfaces when a
//! rider first needs them and keeps them: RSS grows while the riders find
//! new roads, at most to what the whole world takes.
//! `cargo run --release -p ocw-server --example ride_mem -- PKG MINUTES CLIENTS`

#[cfg(target_os = "linux")]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

use ocw_protocol::v1::{self, client_message::Msg as C};
use ocw_protocol::{client_message, encode};

fn rss_mb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
        .unwrap_or(0)
        / 1024
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let pkg = a[1].clone();
    let minutes: u32 = a[2].parse().unwrap();
    let clients: u32 = a[3].parse().unwrap();
    let trust = ocw_worldstore::trust::TrustConfig {
        session_keys: false,
        ..ocw_worldstore::trust::TrustConfig::for_build()
    }
    .trust_store()
    .expect("trust");
    let opts = ocw_worldstore::LoadOptions {
        allow_unsigned: true,
        ..ocw_worldstore::LoadOptions::new(
            trust,
            ocw_worldstore::WorldCache::new(ocw_worldstore::WorldCache::default_root()),
        )
    };
    let t0 = std::time::Instant::now();
    let (course, _, _) =
        ocw_server::worlds::load_course_at(&pkg, None, &opts, true, 1).expect("load");
    // A grid zone loads lean unless OCW_GRID_FULL_LOAD=1 (spec 4.7.4).
    println!(
        "loaded in {:.1} s: RSS {} MB",
        t0.elapsed().as_secs_f64(),
        rss_mb()
    );
    let net = match &course {
        ocw_server::Course::FreeRide { net, .. } => Some(net.clone()),
        _ => None,
    };
    let mut server = ocw_server::GameServer::new(
        course,
        ocw_server::ServerConfig {
            bots: 10,
            allow_echo_bot: true,
            ..Default::default()
        },
    );
    let conns: Vec<_> = (0..clients)
        .map(|i| {
            let c = server.connect();
            let hello = encode(&client_message(C::Hello(v1::Hello {
                protocol_version: ocw_protocol::PROTOCOL_VERSION,
                display_name: format!("Ada Rider {i}"),
                profile: Some(ocw_core::RiderProfile::default().into()),
                ..Default::default()
            })));
            let _ = server.handle(c, &hello);
            c
        })
        .collect();
    let mut seq = 0;
    for s in 0..(minutes * 60) {
        for _ in 0..50 {
            seq += 1;
            for c in &conns {
                let m = encode(&client_message(C::Sample(v1::SensorSample {
                    seq,
                    power_w: Some(500.0),
                    ..Default::default()
                })));
                let _ = server.handle(*c, &m);
            }
            let _ = server.tick();
            let _ = server.take_directed();
        }
        if s % 60 == 0 {
            println!(
                "t {} min: RSS {} MB, edge geometry made {}, tiles resident {}",
                s / 60,
                rss_mb(),
                net.as_ref().map_or(0, |n| n.geometry_made()),
                net.as_ref()
                    .and_then(|n| n.tile_feed())
                    .map_or_else(|| "all".to_string(), |f| f.resident().len().to_string())
            );
        }
    }
}
