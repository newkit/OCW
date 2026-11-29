//! Diagnostic (spec 11.5 *Memory*): the game server's memory when it loads
//! a world package, rides it with 10 bots and the Echo rider, and loads it
//! a second time on a thread while the first is ridden (a world switch to
//! another package), with the server binary's allocator (jemalloc on
//! Linux). `cargo run --release -p ocw-server --example world_mem -- PKG`

#[cfg(target_os = "linux")]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// (RSS, peak RSS) in MB from /proc (Linux; 0 elsewhere).
fn rss_mb() -> (u64, u64) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kb = |key: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
            .unwrap_or(0)
    };
    (kb("VmRSS:") / 1024, kb("VmHWM:") / 1024)
}

fn report(what: &str) {
    let (rss, peak) = rss_mb();
    println!("{what}: RSS {rss} MB (peak so far {peak} MB)");
}

fn ride(server: &mut ocw_server::GameServer, seconds: u32) {
    for _ in 0..(50 * seconds) {
        let _ = server.tick();
    }
}

fn main() {
    let pkg = std::env::args().nth(1).expect("PKG");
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
    report("start");
    let first = ocw_server::worlds::load_course_at(&pkg, None, &opts, true, 1).expect("load");
    report("loaded");
    let mut server = ocw_server::GameServer::new(
        first.0.clone(),
        ocw_server::ServerConfig {
            bots: 10,
            allow_echo_bot: true,
            echo_bot_at_start: true,
            ..Default::default()
        },
    );
    ride(&mut server, 60);
    report("60 s with 10 bots and Echo");
    // Everything the network makes on demand, as if riders had been on
    // every road and junction of the world.
    if let ocw_server::Course::FreeRide { net, .. } = &first.0 {
        for i in 0..net.graph().edges.len() {
            let _ = net.geometry(i);
        }
        for v in 0..net.graph().vertices.len() {
            let _ = net.junctions().rule(net.graph(), v);
        }
    }
    drop(first);
    report("with every road's geometry and junction made");
    let (p, o) = (pkg.clone(), opts.clone());
    let second =
        std::thread::spawn(move || ocw_server::worlds::load_course_at(&p, None, &o, true, 1))
            .join()
            .expect("thread")
            .expect("load");
    report("a second package loaded beside it (a world switch)");
    server.switch_world(second.0, second.1);
    ride(&mut server, 60);
    report("60 s after the switch");
}
