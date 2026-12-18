//! `ocw-bot`: headless remote riders for a game server (spec §11.4).
//!
//! ```text
//! ocw-bot --server HOST[:PORT] --server-cert SHA256 --riders 2 --seconds 120 \
//!         [--route loop | --route-file F.route] [--follow NAME] [--label mac]
//! ocw-bot --join-info https://HOST/join.json[?room=ID] --riders 25 --index 0 \
//!         --name load-marge --seconds 600 --label marge
//! ocw-bot --server HOST[:PORT] --server-cert SHA256 --world GRID_DIR[#ZONE] \
//!         --near X,Z --riders 10 --allow-unsigned
//! ocw-bot verdict --server-stats stats.json --processes 3 --riders-per-process 2 \
//!         [--kiosk NAME] bot-a.log bot-b.log ...
//! ocw-bot relay --listen 127.0.0.1:47900 --upstream 127.0.0.1:47800 --profile bad
//! ocw-bot net-verdict --profile bad desktop=desktop-net.json browser=browser-net.json
//! ```
//!
//! The first forms connect `--riders` riders (one QUIC connection each),
//! on a route or – with a streamed world (`--world`, or the join info's
//! grid version) – on the road network, riding through the junctions,
//! rides until `--seconds` or the server's shutdown, prints progress, and
//! ends with one `OCW-BOT-REPORT {json}` line. Exit code 0 if every rider
//! joined and none lost its connection. The second form checks a whole
//! multiplayer test run (server statistics + every bot process's output).

use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use clap::{Args as ClapArgs, Parser, Subcommand};
use ocw_bot::report::NORMAL_CLOSE;
use ocw_bot::{BotReport, BotRider, Expect, Pacing, RiderConfig, connect_hint, pacing, verdict};
use ocw_core::SIM_DT;
use ocw_server::net::{ClientOptions, LinkStatus, NetClient, ServerTrust};
use ocw_server::stats::ServerReport;
use ocw_world::Route;

#[derive(Parser)]
#[command(
    version,
    about = "Open Cycling World headless bot client (multiplayer test)",
    args_conflicts_with_subcommands = true
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
    #[command(flatten)]
    ride: RideArgs,
}

#[derive(Subcommand)]
enum Cmd {
    /// Check a multiplayer test run: the server's --stats-file and the
    /// output of every bot process.
    Verdict(VerdictArgs),
    /// A UDP relay between clients and a server with a network profile
    /// (spec 11.4.2 S8, 6.2.1 N12): latency, jitter, loss, bursts,
    /// reordering, duplicates, outages.
    Relay(RelayArgs),
    /// Check what clients measured over the relay against a profile's
    /// thresholds (spec 6.2.1 *Pass / fail*): NAME=FILE with each client's
    /// network numbers (`net.stats json`, `window.ocw.netStats().net`).
    NetVerdict(NetVerdictArgs),
}

#[derive(ClapArgs)]
struct RelayArgs {
    /// Where the clients send to (UDP).
    #[arg(long, value_name = "ADDR")]
    listen: std::net::SocketAddr,
    /// The server's UDP address (QUIC or WebTransport).
    #[arg(long, value_name = "ADDR")]
    upstream: std::net::SocketAddr,
    /// lan, home-wifi, mobile-4g, transatlantic, bad, reference, reordering.
    #[arg(long, default_value = "reference")]
    profile: String,
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// Added to the relay's clock for the profile's outages (s; mobile-4g
    /// has its first at 120 s: 90 puts it 30 s into the run).
    #[arg(long, default_value_t = 0.0)]
    clock_offset: f64,
    /// Stop after this many seconds (0: until killed).
    #[arg(long, default_value_t = 0.0)]
    seconds: f64,
    /// The relay's counts (JSON), rewritten every 2 s and at the end.
    #[arg(long, value_name = "PATH")]
    stats_file: Option<PathBuf>,
}

#[derive(ClapArgs)]
struct NetVerdictArgs {
    #[arg(long)]
    profile: String,
    /// NAME=FILE: a client's network numbers (JSON).
    clients: Vec<String>,
}

#[derive(ClapArgs)]
struct RideArgs {
    /// The game server (`ocw-server --listen`): HOST[:PORT], default port
    /// 47800; or `https://HOST[:PORT]` for its WebTransport endpoint
    /// (`--webtransport`, default port 47801), as the browser app joins.
    /// Required: no default (not the public server either, spec 11.5).
    #[arg(long, value_name = "ADDR")]
    server: Option<String>,
    /// SHA-256 fingerprint of the server's certificate (ocw-server prints
    /// it; for https:// the WebTransport certificate's `cert-hash`).
    #[arg(long, value_name = "SHA256")]
    server_cert: Option<String>,
    /// Development only: accept any certificate of a server on this machine.
    #[arg(long, conflicts_with = "server_cert")]
    insecure_dev: bool,
    /// The server's join info (`https://HOST/join.json`, with `?room=ID`
    /// for a room): its link, certificate, room and streamed world (the
    /// grid version's root on the same site, the riders' start). Instead
    /// of --server / --server-cert. Anonymous; no room is created.
    #[arg(long, value_name = "URL", conflicts_with_all = ["server", "server_cert"])]
    join_info: Option<String>,
    /// A streamed world's grid version on this computer (`DIR[#ZONE]`, its
    /// `root.json` / `grid.json`) or on a files site (`https://…/root.json#ZONE`):
    /// the riders ride its road network (free ride / a route on the graph).
    /// Default with --join-info: the join info's grid version.
    #[arg(long, value_name = "GRID")]
    world: Option<String>,
    /// Where the world's graph blocks are loaded first (package metres
    /// X,Z: the server's start; default the join info's `world_start`,
    /// else the middle of the zone).
    #[arg(long, value_name = "X,Z", value_parser = parse_xz)]
    near: Option<[f64; 2]>,
    /// Accept an unsigned grid on this computer (local test worlds).
    #[arg(long)]
    allow_unsigned: bool,
    /// Trust the development root key (test grids signed with it).
    #[arg(long)]
    trust_dev_root: bool,
    /// Where a world from a files site is cached (default: a folder of
    /// this process under the temp directory, removed at the end).
    #[arg(long, value_name = "DIR")]
    world_cache: Option<PathBuf>,
    /// The seed of the riders' exit choices at junctions (with the
    /// rider's index): the same seed rides the same way.
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// Riders in this process (one connection each).
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=200))]
    riders: u32,
    /// Ride this long (s); 0 = until the server shuts down.
    #[arg(long, default_value_t = 60.0)]
    seconds: f64,
    /// Label of this process in the report (e.g. the OS; never a host name).
    #[arg(long, default_value = std::env::consts::OS)]
    label: String,
    /// Rider names are PREFIX-1, PREFIX-2, … (default: the label).
    #[arg(long, conflicts_with = "name")]
    name_prefix: Option<String>,
    /// Rider names for the load test: PREFIX-NNN with the rider's number
    /// across all processes (--index + 1 …, zero-padded: load-marge-017).
    #[arg(long, value_name = "PREFIX")]
    name: Option<String>,
    /// A progress line per rider every this many seconds (bytes, snapshot
    /// intervals, position jumps); 0: none.
    #[arg(long, default_value_t = 5.0)]
    log_every: f64,
    /// Index of the first rider across all bot processes (gaps, looks).
    #[arg(long, default_value_t = 0)]
    index: u32,
    /// Test route the server rides (`ocw-server --test-route`).
    #[arg(long, default_value = "loop", value_parser = ["loop", "hills"])]
    route: String,
    /// Route file the server rides (`ocw-server --route-file`).
    #[arg(long, value_name = "PATH")]
    route_file: Option<PathBuf>,
    /// Join this room of the server (spec 6.2 *Rooms*, a hosted ride's
    /// id); none: its room `main`.
    #[arg(long, value_name = "ID")]
    room: Option<String>,
    /// Base power in watts.
    #[arg(long, default_value_t = 200.0)]
    power: f64,
    /// Rider weight in kg.
    #[arg(long, default_value_t = 75.0)]
    weight: f64,
    /// Ride a few metres ahead of this rider (display name), e.g. the
    /// kiosk's, so the bots stay on its screen; without it in the session
    /// the bots ride their own power.
    #[arg(long, value_name = "NAME")]
    follow: Option<String>,
    /// Let all nearby riders hear the bots in voice (*Who hears me: All
    /// nearby*, spec §7.1.7 Q8; the default is no one) – for the voice
    /// tests, where a page plays a bot's (fake) voice.
    #[arg(long)]
    voice_nearby: bool,
    /// Give up on a rider without a Welcome after this many seconds.
    #[arg(long, default_value_t = 25.0)]
    join_timeout: f64,
    /// Restart each rider's ride this many seconds after it joined (spec
    /// 6.1 *Restart on a server*: back to the server's start place; the
    /// multiplayer test checks it). An older server cannot: the report
    /// says so.
    #[arg(long, value_name = "S")]
    restart_after: Option<f64>,
    /// Also write the report (JSON) to this file.
    #[arg(long, value_name = "PATH")]
    report: Option<PathBuf>,
}

#[derive(ClapArgs)]
struct VerdictArgs {
    /// The server's statistics (`ocw-server --stats-file`).
    #[arg(long, value_name = "PATH")]
    server_stats: PathBuf,
    /// Bot processes started (each output file is one).
    #[arg(long)]
    processes: usize,
    #[arg(long, default_value_t = 1)]
    riders_per_process: u32,
    /// Display name of a GUI client that takes part (the kiosk, a camera
    /// client); repeatable.
    #[arg(long = "client", value_name = "NAME")]
    clients: Vec<String>,
    /// Minimum metres every bot rider must ride.
    #[arg(long, default_value_t = 20.0)]
    min_ridden_m: f64,
    /// The session has road traffic (spec 18E T5): every bot rider must
    /// get road vehicles near it.
    #[arg(long)]
    traffic: bool,
    /// The session rides a streamed world's road network (free ride):
    /// each rider must see another (not every one), read every path, and
    /// the field must choose exits at junctions.
    #[arg(long)]
    road_network: bool,
    /// Output of each bot process (with its OCW-BOT-REPORT line), or its
    /// --report file (JSON).
    outputs: Vec<PathBuf>,
}

fn main() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                // The transport logs addresses at info: keep them out.
                .unwrap_or_else(|_| "info,quinn=warn,ocw_server::net=warn".into()),
        )
        .init();
    let cli = Cli::parse();
    let code = match cli.cmd {
        Some(Cmd::Verdict(v)) => run_verdict(&v),
        Some(Cmd::Relay(r)) => run_relay(&r),
        Some(Cmd::NetVerdict(v)) => run_net_verdict(&v),
        None => ride(&cli.ride),
    };
    std::process::exit(code);
}

/// The relay's loop: one listening socket for the clients, one socket per
/// client towards the server, polled every half millisecond.
fn run_relay(a: &RelayArgs) -> i32 {
    use ocw_bot::relay::{Delivery, RelayCore};
    use std::net::UdpSocket;
    let profile = ocw_server::netsim::Profile::named(&a.profile)
        .unwrap_or_else(|| fail(format!("unknown profile {}", a.profile)));
    let listen = UdpSocket::bind(a.listen).unwrap_or_else(|e| fail(format!("listen: {e}")));
    listen.set_nonblocking(true).unwrap_or_else(|e| fail(e));
    let mut core = RelayCore::new(profile, a.seed, a.clock_offset);
    let mut upstream: Vec<UdpSocket> = Vec::new();
    let any = if a.upstream.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let start = Instant::now();
    let mut next_stats = 0.0;
    let mut buf = vec![0u8; 65536];
    eprintln!(
        "ocw-bot relay: profile {} on {} (offset {} s)",
        a.profile,
        a.listen.port(),
        a.clock_offset
    );
    let write_stats = |core: &RelayCore, at: f64| {
        if let Some(p) = &a.stats_file {
            let v = serde_json::json!({
                "profile": a.profile, "seconds": at, "stats": core.stats(),
            });
            let _ = std::fs::write(p, v.to_string());
        }
    };
    loop {
        let now = start.elapsed().as_secs_f64();
        if a.seconds > 0.0 && now >= a.seconds {
            write_stats(&core, now);
            return 0;
        }
        while let Ok((n, from)) = listen.recv_from(&mut buf) {
            let (flow, new) = core.from_client(now, from, buf[..n].to_vec());
            if new {
                let s = UdpSocket::bind(any).unwrap_or_else(|e| fail(format!("upstream: {e}")));
                s.set_nonblocking(true).unwrap_or_else(|e| fail(e));
                debug_assert_eq!(flow, upstream.len());
                upstream.push(s);
            }
        }
        for (flow, s) in upstream.iter().enumerate() {
            while let Ok((n, _)) = s.recv_from(&mut buf) {
                core.from_server(now, flow, buf[..n].to_vec());
            }
        }
        for d in core.due(now) {
            match d {
                Delivery::ToServer { flow, bytes } => {
                    let _ = upstream[flow].send_to(&bytes, a.upstream);
                }
                Delivery::ToClient { client, bytes } => {
                    let _ = listen.send_to(&bytes, client);
                }
            }
        }
        if now >= next_stats {
            next_stats = now + 2.0;
            write_stats(&core, now);
        }
        thread::sleep(Duration::from_micros(500));
    }
}

/// The thresholds of a profile on every client's numbers; exit 0 when all
/// pass. Prints one line per check and a JSON line `OCW-NET-VERDICT`.
fn run_net_verdict(a: &NetVerdictArgs) -> i32 {
    let mut all = Vec::new();
    for c in &a.clients {
        let (name, path) = c
            .split_once('=')
            .unwrap_or_else(|| fail(format!("{c}: NAME=FILE")));
        let text = std::fs::read_to_string(path).unwrap_or_else(|e| fail(format!("{path}: {e}")));
        let v: serde_json::Value =
            serde_json::from_str(&text).unwrap_or_else(|e| fail(format!("{path}: {e}")));
        all.extend(ocw_bot::netcheck::check(&a.profile, name, &v));
    }
    for c in &all {
        println!(
            "{} {}: {}",
            if c.pass { "PASS" } else { "FAIL" },
            c.name,
            c.value
        );
    }
    let ok = !all.is_empty() && all.iter().all(|c| c.pass);
    println!(
        "OCW-NET-VERDICT {}",
        serde_json::json!({"profile": a.profile, "pass": ok, "checks": all})
    );
    println!("RESULT: {}", if ok { "PASS" } else { "FAIL" });
    i32::from(!ok)
}

/// `X,Z` in package metres.
fn parse_xz(v: &str) -> Result<[f64; 2], String> {
    let (x, z) = v.split_once(',').ok_or("X,Z")?;
    let p = [
        x.trim().parse::<f64>().map_err(|e| e.to_string())?,
        z.trim().parse::<f64>().map_err(|e| e.to_string())?,
    ];
    if p.iter().all(|c| c.is_finite()) {
        Ok(p)
    } else {
        Err("not a place".into())
    }
}

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("ocw-bot: {msg}");
    std::process::exit(2);
}

/// The route and the SHA-256 of its file (empty for a test route).
fn load_route(args: &RideArgs) -> (Route, String) {
    let Some(path) = &args.route_file else {
        let route = if args.route == "hills" {
            Route::test_hills()
        } else {
            Route::test_loop()
        };
        return (route, String::new());
    };
    let bytes = std::fs::read(path).unwrap_or_else(|e| fail(format!("{}: {e}", path.display())));
    let sha = ocw_server::net::tls::fingerprint(&bytes);
    let text =
        String::from_utf8(bytes).unwrap_or_else(|e| fail(format!("{}: {e}", path.display())));
    let route = ocw_world::RouteFile::parse(&text)
        .and_then(|f| f.to_route().map_err(|e| e.to_string()))
        .unwrap_or_else(|e| fail(format!("{}: {e}", path.display())));
    (route, sha)
}

struct Link {
    rider: BotRider,
    net: Option<NetClient>,
}

fn ride(args: &RideArgs) -> i32 {
    let joined = args.join_info.as_deref().map(|url| {
        let j = ocw_bot::join::fetch(url).unwrap_or_else(|e| fail(e));
        tracing::info!(
            world = j.grid_root.as_deref().unwrap_or("(none)"),
            room = j.room.as_deref().unwrap_or("main"),
            "join info read"
        );
        j
    });
    let server_spec = joined.as_ref().map(|j| j.server.clone());
    let cert = joined
        .as_ref()
        .and_then(|j| j.cert.clone())
        .or_else(|| args.server_cert.clone());
    let room = args
        .room
        .clone()
        .or_else(|| joined.as_ref().and_then(|j| j.room.clone()));
    let spec = ocw_bot::server_or_why(server_spec.as_deref().or(args.server.as_deref()))
        .unwrap_or_else(|why| fail(why));
    // https://…: the WebTransport endpoint (spec §14 Phase 10 B3).
    let web = spec.starts_with("https://");
    let (addr, server_name) = if web {
        let (_, addr) =
            ocw_server::net::webtransport::resolve_url(spec).unwrap_or_else(|e| fail(e));
        (addr, String::new())
    } else {
        ocw_server::net::resolve(spec).unwrap_or_else(|e| fail(e))
    };
    let trust = ServerTrust::for_server(addr, cert.as_deref(), args.insecure_dev)
        .unwrap_or_else(|e| fail(e));
    let (route, route_sha256) = load_route(args);
    let prefix = args
        .name_prefix
        .clone()
        .unwrap_or_else(|| args.label.clone());
    // A streamed world (spec 4.7.4): its road network, one per process.
    let world_spec = args
        .world
        .clone()
        .or_else(|| joined.as_ref().and_then(|j| j.grid_root.clone()));
    let mut cache_dir_made = None;
    let mut world = world_spec.map(|w| {
        let source = if w.starts_with("https://") || w.starts_with("http://") {
            let dir = args.world_cache.clone().unwrap_or_else(|| {
                let d = std::env::temp_dir().join(format!("ocw-bot-{}", std::process::id()));
                cache_dir_made = Some(d.clone());
                d
            });
            ocw_bot::world::WorldSource::Http {
                root_url: w.clone(),
                extra_hosts: joined
                    .as_ref()
                    .and_then(|j| j.host.clone())
                    .into_iter()
                    .collect(),
                cache_dir: dir,
                trust_dev_root: args.trust_dev_root,
            }
        } else {
            ocw_bot::world::WorldSource::Local {
                spec: w.clone(),
                allow_unsigned: args.allow_unsigned,
            }
        };
        let near = args.near.or_else(|| joined.as_ref().and_then(|j| j.start));
        let world = ocw_bot::world::BotWorld::open(&source, near)
            .unwrap_or_else(|e| fail(format!("world {w}: {e}")));
        let st = world.stats();
        tracing::info!(
            world = %st.name,
            blocks = format!("{} of {}", st.blocks, st.zone_blocks),
            edges = st.edges,
            open_ms = format!("{:.0}", st.open_ms),
            "streamed world opened lean"
        );
        world
    });
    let mut meter = ocw_bot::cost::CostMeter::new();
    tracing::info!(
        route = route.id(),
        length_km = format!("{:.2}", route.length() / 1000.0),
        riders = args.riders,
        label = %args.label,
        "starting bots"
    );
    let start = Instant::now();
    // The wall clock goes on while a machine sleeps, the monotonic one
    // does not (macOS): the difference is the time suspended.
    let wall_start = SystemTime::now();
    let mut links: Vec<Link> = (0..args.riders)
        .map(|i| {
            let k = args.index + i;
            let (bike, look) = ocw_server::bot_bike(k);
            let name = match &args.name {
                Some(p) => ocw_bot::padded_name(p, k),
                None => ocw_bot::rider_name(&prefix, i),
            };
            let config = RiderConfig {
                name,
                weight_kg: args.weight,
                bike,
                look,
                pacing: Pacing {
                    base_w: ocw_bot::rider_power_w(args.power, k),
                    phase: f64::from(k) * 1.7,
                    follow: args.follow.clone().map(|n| (n, pacing::follow_gap_m(k))),
                },
                restart_after_s: args.restart_after,
            };
            let rider = match &world {
                Some(w) => BotRider::free_ride(
                    config,
                    w.network().clone(),
                    args.seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ u64::from(k),
                ),
                None => BotRider::new(config, route.clone()),
            }
            .with_room(room.clone());
            let net = if web {
                NetClient::connect_web(spec, &trust, ClientOptions::default())
            } else {
                NetClient::connect(addr, &server_name, &trust, ClientOptions::default())
            }
            .unwrap_or_else(|e| fail(e));
            let mut rider = rider;
            let hello = rider.hello();
            rider.count_tx(hello.len());
            net.send(hello);
            if args.voice_nearby {
                net.send(ocw_protocol::encode(&ocw_protocol::client_message(
                    ocw_protocol::v1::client_message::Msg::VoiceAudience(
                        ocw_protocol::v1::VoiceAudience {
                            heard_by: ocw_protocol::v1::VoiceHeardBy::Nearby as i32,
                            ..Default::default()
                        },
                    ),
                )));
            }
            Link {
                rider,
                net: Some(net),
            }
        })
        .collect();
    let tick = Duration::from_secs_f64(SIM_DT);
    let mut next = Instant::now();
    let mut next_log = if args.log_every > 0.0 {
        args.log_every
    } else {
        f64::INFINITY
    };
    let mut next_world = 0.0;
    loop {
        let now = start.elapsed().as_secs_f64();
        // The world's graph blocks around the riders (spec 4.7.5 E2).
        if let Some(w) = &mut world
            && now >= next_world
        {
            next_world = now + 0.5;
            let places: Vec<[f64; 2]> = links.iter().filter_map(|l| l.rider.place()).collect();
            let in_use = links.iter().flat_map(|l| l.rider.edges_in_use()).collect();
            if let Some(net) = w.update(now, &places, in_use) {
                for l in &mut links {
                    if !l.rider.grow_network(net.clone()) {
                        tracing::warn!(
                            rider = l.rider.name(),
                            "a road of the path left the network"
                        );
                    }
                }
            }
        }
        for l in &mut links {
            let Some(net) = &l.net else { continue };
            let received = net.receive();
            if !received.is_empty() {
                let unix_ms = wall_ms();
                for m in received {
                    l.rider.count_rx(m.len());
                    l.rider.observe_timing(&m, now, unix_ms);
                    l.rider.on_message(&m, now);
                }
            }
            if let Some(rtt) = net.rtt() {
                l.rider.set_snapshot_age(rtt.as_secs_f64() / 2.0);
            }
            if let LinkStatus::Closed(reason) = net.status() {
                l.rider.close(&reason, now);
            }
            if !l.rider.riding() && !l.rider.closed() && now > args.join_timeout {
                l.rider.close(
                    &format!("no Welcome within {:.0} s", args.join_timeout),
                    now,
                );
            }
            for m in l.rider.tick(now) {
                l.rider.count_tx(m.len());
                net.send(m);
            }
            if l.rider.closed()
                && let Some(net) = l.net.take()
            {
                net.close();
            }
        }
        if now >= next_log {
            next_log += args.log_every;
            for l in &links {
                let (r, t) = l.rider.live();
                let s = l.rider.state();
                let t = t.unwrap_or_default();
                tracing::info!(
                    rider = l.rider.name(),
                    t = format!("{now:.0}s"),
                    distance_m = format!("{:.0}", s.distance),
                    speed_kmh = format!("{:.1}", s.speed * 3.6),
                    rx_kb = format!("{:.1}", r.rx_bytes as f64 / 1024.0),
                    tx_kb = format!("{:.1}", r.tx_bytes as f64 / 1024.0),
                    snapshots = r.snapshots,
                    interval_ms = format!(
                        "p50 {:.0} p95 {:.0} max {:.0}",
                        t.interval_p50_ms, t.interval_p95_ms, t.interval_max_ms
                    ),
                    position_jumps = r.position_jumps,
                    prediction_max_m = format!("{:.2}", r.prediction_error_max_m),
                    junctions = r.junctions,
                    turns = r.turns_chosen,
                    // A lost link ends the rider (no reconnect).
                    reconnects = 0,
                    riders_seen = r.max_riders_seen,
                    following = r.following,
                    "progress"
                );
            }
            if let Some(c) = meter.cost(args.riders) {
                tracing::info!(
                    cost = c.line(),
                    world = world.as_ref().map(|w| {
                        let st = w.stats();
                        format!(
                            "{} of {} blocks, {} edges",
                            st.blocks, st.zone_blocks, st.edges
                        )
                    }),
                    "process"
                );
            }
        }
        let all_closed = links.iter().all(|l| l.rider.closed());
        if all_closed || (args.seconds > 0.0 && now >= args.seconds) {
            break;
        }
        next += tick;
        match next.checked_duration_since(Instant::now()) {
            Some(wait) => thread::sleep(wait),
            // Fell behind (a stalled machine): do not try to catch up.
            None => next = Instant::now(),
        }
    }
    let end = start.elapsed().as_secs_f64();
    let wall = wall_start.elapsed().map_or(end, |d| d.as_secs_f64());
    let suspended_s = (wall - end).max(0.0);
    for l in &mut links {
        l.rider.close("bot finished", end);
        if let Some(net) = l.net.take() {
            net.close();
        }
    }
    let riders: Vec<_> = links.iter().map(|l| l.rider.report()).collect();
    let route_id = match &world {
        // The server's course as its Welcome named it.
        Some(_) => riders
            .iter()
            .find(|r| r.joined_at_s.is_some())
            .map(|r| r.route_id.clone())
            .unwrap_or_default(),
        None => route.id().to_owned(),
    };
    let cost = meter.cost(args.riders);
    let report = BotReport {
        label: args.label.clone(),
        os: std::env::consts::OS.to_owned(),
        route_id,
        route_sha256,
        seconds: end,
        suspended_s,
        riders,
        cost,
        world: world.as_ref().map(|w| w.stats()),
    };
    drop(world);
    if let Some(d) = cache_dir_made {
        let _ = std::fs::remove_dir_all(d);
    }
    let mut ok = true;
    let port = addr.port();
    if let Some(n) = ocw_bot::report::suspend_note(suspended_s) {
        println!("note: {n}");
    }
    for r in &report.riders {
        let closed = r.closed.clone().unwrap_or_default();
        let normal = NORMAL_CLOSE.iter().any(|n| closed.contains(n));
        let good = r.joined_at_s.is_some() && r.rejected.is_none() && normal;
        ok &= good;
        println!(
            "{} {}: {} snapshots, saw {} riders ({} others), rode {:.0} m, prediction mean {:.3} m / max {:.2} m, end: {closed}",
            if good { "ok  " } else { "FAIL" },
            r.name,
            r.snapshots,
            r.max_riders_seen,
            r.others_seen.len(),
            r.ridden_m(),
            r.prediction_error_mean_m(),
            r.prediction_error_max_m,
        );
        if let Some(why) = &r.rejected {
            println!("     rejected: {why}");
        }
        if let Some(hint) = connect_hint(&closed, port) {
            println!("     {hint}");
        }
        if let Some(t) = &r.timing {
            println!("     timing: {}", t.line());
        }
        if r.free_ride {
            println!(
                "     road network: {} path updates ({} resets, {} unreadable), {} junctions, {} exits chosen, {} position jumps, rx {:.0} kB / tx {:.0} kB",
                r.path_updates,
                r.path_resets,
                r.path_errors,
                r.junctions,
                r.turns_chosen,
                r.position_jumps,
                r.rx_bytes as f64 / 1024.0,
                r.tx_bytes as f64 / 1024.0
            );
        }
    }
    if let Some(c) = &report.cost {
        println!("cost: {}", c.line());
    }
    println!("{}", report.to_line());
    if let Some(path) = &args.report
        && let Err(e) = path
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| {
                std::fs::write(path, serde_json::to_string_pretty(&report).expect("data"))
            })
    {
        eprintln!("{}: {e}", path.display());
    }
    if ok { 0 } else { 1 }
}

/// The wall clock in Unix ms (with sub-ms precision), for snapshot ages.
fn wall_ms() -> f64 {
    SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

fn run_verdict(args: &VerdictArgs) -> i32 {
    let text = std::fs::read_to_string(&args.server_stats)
        .unwrap_or_else(|e| fail(format!("{}: {e}", args.server_stats.display())));
    let server = ServerReport::from_json(&text)
        .unwrap_or_else(|e| fail(format!("{}: {e}", args.server_stats.display())));
    let mut bots = Vec::new();
    for path in &args.outputs {
        let out = std::fs::read_to_string(path).unwrap_or_default();
        // A process's output with its report line, or its `--report` file
        // (JSON; whole even where a long line is cut on the way).
        let found = if out.trim_start().starts_with('{') {
            vec![serde_json::from_str::<BotReport>(&out).map_err(|e| e.to_string())]
        } else {
            BotReport::from_output(&out)
        };
        match found.into_iter().next() {
            Some(Ok(r)) => bots.push(r),
            Some(Err(e)) => println!("FAIL {}: unreadable report: {e}", path.display()),
            None => println!(
                "FAIL {}: no report (the bot did not finish)",
                path.display()
            ),
        }
    }
    let expect = Expect {
        bot_processes: args.processes,
        riders_per_process: args.riders_per_process,
        clients: args.clients.clone(),
        min_ridden_m: args.min_ridden_m,
        traffic: args.traffic,
        road_network: args.road_network,
        ..Default::default()
    };
    let v = verdict(&server, &bots, &expect);
    for line in v.lines() {
        println!("{line}");
    }
    if v.passed() { 0 } else { 1 }
}
